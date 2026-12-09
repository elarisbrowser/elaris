#include "background_workers.h"

#include <AK/NeverDestroyed.h>
#include <AK/QuickSort.h>

#include <LibCore/EventLoop.h>
#include <LibCore/Process.h>
#include <LibWebView/Application.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WorkerAgentManager.h>

#include <signal.h>

#include "message_router.h"

namespace Elaris::Extensions {

using WebView::WorkerAgentManager;

// How often the browser looks for the end of a process it closed. The child's exit reaches no object of this layer, so
// it is looked for; the poll is only ever running while a process is on its way out.
static constexpr auto exit_poll_interval = AK::Duration::from_milliseconds(10);

static bool process_exists(int pid) {
    return pid > 0 && (kill(pid, 0) == 0 || errno != ESRCH);
}

BackgroundWorkers& BackgroundWorkers::the() {
    static NeverDestroyed<BackgroundWorkers> workers;
    return *workers;
}

ErrorOr<void> BackgroundWorkers::start(String const& extension, u64 generation, URL::URL script_url,
                                       Web::HTML::WorkerType type) {
    if (auto floor = m_floors.get(extension); floor.has_value() && generation < *floor)
        return Error::from_string_literal("The extension was revoked after this generation");

    // The script is the extension's own, checked before anything running is given up for it.
    auto origin = script_url.origin();
    if (origin.scheme() != "chrome-extension"sv || origin.host().serialize() != extension)
        return Error::from_string_literal("The worker script is not in the extension's own package");

    // One worker per extension: a newer registration takes the place of the one running. Its process is closed, and
    // the new one is started when that is gone, so the two never overlap.
    if (auto old = m_records.take(extension); old.has_value()) {
        finish_all(**old);
        retire(**old, false);
    }

    auto record = make<Record>();
    record->info.extension = extension;
    record->info.generation = generation;
    record->script_url = move(script_url);
    record->type = type;
    record->wanted = true;
    auto& stored = *record;
    m_records.set(extension, move(record));
    return launch(stored);
}

ErrorOr<void> BackgroundWorkers::launch(Record& record) {
    if (!record.wanted || record.agent.has_value())
        return {};
    // One process per extension: the one that was told to go is gone before the next is launched.
    if (is_retiring(record.info.extension)) {
        did_change(record, WorkerState::Starting);
        return {};
    }
    if (!m_observing) {
        m_observing = true;
        WorkerAgentManager::the().set_extension_worker_observer(
            [this](Web::HTML::WorkerAgentId agent, WorkerAgentManager::ExtensionWorkerEvent event) {
                handle(agent, static_cast<int>(event));
            });
        WorkerAgentManager::the().set_extension_event_observer(
            [this](Web::HTML::WorkerAgentId agent, u64 event_id, bool dispatched) {
                did_finish_event(agent, event_id, dispatched);
            });
    }
    // Always the normal session: an extension's worker never runs in a private one.
    auto started = WorkerAgentManager::the().start_extension_worker({
        .session = WebView::Application::default_session(),
        .extension_id = record.info.extension,
        .script_url = record.script_url,
        .type = record.type,
    });
    if (started.is_error()) {
        record.wanted = false;
        finish_all(record);
        did_end_unexpectedly(record);
        // Whatever was waiting for this worker, such as a message sent while the last process was still ending.
        MessageRouter::the().wake_failed(record.info.extension);
        // A replacement that waited for the old process reported Starting.
        record.info.pid = 0;
        did_change(record, WorkerState::Stopped);
        return started.release_error();
    }
    record.wanted = false;
    record.agent = started.value().agent_id;
    record.process = started.value().process->make_weak_ptr<WebView::WebContentClient>();
    record.info.pid = started.value().process->pid();
    ++record.info.starts;
    m_by_agent.set(started.value().agent_id, record.info.extension);
    did_change(record, WorkerState::Starting);

    // A worker whose script never finishes running is a failed start.
    auto extension = record.info.extension;
    record.start_timer = Core::Timer::create_single_shot(m_limits.start_timeout, [this, extension] {
        auto found = m_records.get(extension);
        if (!found.has_value() || (*found)->info.state != WorkerState::Starting)
            return;
        auto& stale = **found;
        finish_all(stale);
        retire(stale, true);
        did_end_unexpectedly(stale);
    });
    record.start_timer->start();
    send_queued(record);
    return {};
}

void BackgroundWorkers::send_queued(Record& record) {
    auto queue = move(record.queue);
    for (auto id : queue) {
        auto item = record.items.get(id);
        if (!item.has_value())
            continue;
        if (record.agent.has_value() && WorkerAgentManager::the().dispatch_extension_event(
                                            *record.agent, id, static_cast<u8>((*item)->kind), (*item)->payload)) {
            (*item)->sent = true;
            continue;
        }
        record.items.remove(id);
        notify({.is_event = true, .extension = record.info.extension, .generation_or_event = id});
    }
}

void BackgroundWorkers::handle(Web::HTML::WorkerAgentId agent, int event) {
    auto extension = m_by_agent.get(agent);
    if (!extension.has_value())
        return;
    auto found = m_records.get(*extension);
    if (!found.has_value())
        return;
    auto& record = **found;
    using Event = WorkerAgentManager::ExtensionWorkerEvent;
    switch (static_cast<Event>(event)) {
    case Event::ScriptRan:
        if (record.info.state != WorkerState::Starting)
            break;
        record.start_timer = nullptr;
        did_change(record, WorkerState::Running);
        // A worker that stays up is forgiven what went before.
        record.stable_timer =
            Core::Timer::create_single_shot(m_limits.stable_after, [&record] { record.failures = 0; });
        record.stable_timer->start();
        settle_idle(record);
        break;
    case Event::ScriptFailed:
    case Event::Died:
    case Event::Closed: {
        // The worker is gone or going, and nothing asked it to: whatever it held is lost, and a process that is
        // still there is not left behind.
        m_by_agent.remove(agent);
        record.agent = {};
        MessageRouter::the().worker_ended(agent, *extension);
        auto process = move(record.process);
        auto pid = record.info.pid;
        finish_all(record);
        retire_process(*extension, pid, move(process), true);
        record.idle_timer = nullptr;
        record.start_timer = nullptr;
        record.stable_timer = nullptr;
        // A worker that closes itself is not a fault; one that fails to start or is lost is.
        if (static_cast<Event>(event) != Event::Closed)
            did_end_unexpectedly(record);
        did_change(record, WorkerState::Stopping);
        break;
    }
    }
}

void BackgroundWorkers::did_end_unexpectedly(Record& record) {
    ++record.failures;
    auto backoff = m_limits.restart_backoff;
    for (u32 i = 1; i < record.failures && backoff < m_limits.restart_backoff_max; ++i)
        backoff = backoff + backoff;
    if (backoff > m_limits.restart_backoff_max)
        backoff = m_limits.restart_backoff_max;
    record.blocked_until = MonotonicTime::now() + backoff;
}

ErrorOr<u64> BackgroundWorkers::dispatch(String const& extension, ExtensionEvent kind, String const& payload) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return Error::from_string_literal("The extension has no worker");
    auto& record = **found;
    auto running = record.agent.has_value();
    if (!running && MonotonicTime::now() < record.blocked_until)
        return Error::from_string_literal("The extension's worker keeps ending, and is not started again yet");

    auto id = ++m_next_id;
    auto item = make<Item>();
    item->is_event = true;
    item->kind = kind;
    item->payload = payload;
    // An event, like a hold, is bounded: a worker that has not answered by then is ended.
    auto& added = *item;
    record.items.set(id, move(item));
    arm_item_timer(record, id, added);
    record.idle_timer = nullptr;

    if (running) {
        if (!WorkerAgentManager::the().dispatch_extension_event(*record.agent, id, static_cast<u8>(kind), payload)) {
            record.items.remove(id);
            settle_idle(record);
            return Error::from_string_literal("The extension's worker cannot take events");
        }
        record.items.get(id).value()->sent = true;
        return id;
    }
    // No process yet: the event waits, in order, and starts one as soon as the last is gone.
    record.queue.append(id);
    record.wanted = true;
    if (auto result = launch(record); result.is_error()) {
        // The caller is told by the error, and was given no ID to be told of again.
        withdraw(id);
        return result.release_error();
    }
    return id;
}

void BackgroundWorkers::did_finish_event(Web::HTML::WorkerAgentId agent, u64 event_id, bool dispatched) {
    auto extension = m_by_agent.get(agent);
    if (!extension.has_value())
        return;
    auto found = m_records.get(*extension);
    if (!found.has_value())
        return;
    auto& record = **found;
    // An answer for an id the worker was not sent, or sent before it was restarted, or a second answer, is ignored.
    auto item = record.items.get(event_id);
    if (!item.has_value() || !(*item)->is_event || !(*item)->sent)
        return;
    record.items.remove(event_id);
    notify({.is_event = true,
            .extension = record.info.extension,
            .generation_or_event = event_id,
            .result = dispatched ? EventResult::Dispatched : EventResult::Failed});
    settle_idle(record);
}

ErrorOr<u64> BackgroundWorkers::acquire_hold(String const& extension) {
    auto found = m_records.get(extension);
    if (!found.has_value() || !(*found)->agent.has_value())
        return Error::from_string_literal("The extension has no worker to hold");
    auto& record = **found;
    auto id = ++m_next_id;
    auto item = make<Item>();
    auto& added = *item;
    record.items.set(id, move(item));
    arm_item_timer(record, id, added);
    record.idle_timer = nullptr;
    return id;
}

void BackgroundWorkers::release_hold(String const& extension, u64 hold) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return;
    auto item = (*found)->items.get(hold);
    if (!item.has_value() || (*item)->is_event)
        return;
    (*found)->items.remove(hold);
    settle_idle(**found);
}

void BackgroundWorkers::time_out(String const& extension, u64 id) {
    auto found = m_records.get(extension);
    if (!found.has_value() || !(*found)->items.contains(id))
        return;
    auto& record = **found;
    // Whatever kept the worker has not finished in time. It is ended, not waited for, and counts as a failure. Only an
    // event whose own deadline it was is reported as having timed out; the others were lost with the worker.
    auto expired = record.items.get(id);
    finish_all(record, expired.has_value() && (*expired)->is_event ? Optional<u64>{id} : Optional<u64>{});
    retire(record, true);
    did_end_unexpectedly(record);
}

void BackgroundWorkers::arm_item_timer(Record& record, u64 id, Item& item) {
    auto extension = record.info.extension;
    item.timer =
        Core::Timer::create_single_shot(m_limits.event_timeout, [this, extension, id] { time_out(extension, id); });
    item.timer->start();
}

void BackgroundWorkers::finish_all(Record& record, Optional<u64> expired) {
    auto items = move(record.items);
    record.queue.clear();
    // In the order they were sent.
    Vector<u64> ids;
    for (auto& entry : items) {
        if (entry.value->is_event)
            ids.append(entry.key);
    }
    quick_sort(ids);
    for (auto id : ids) {
        notify({.is_event = true,
                .extension = record.info.extension,
                .generation_or_event = id,
                .result = expired == id ? EventResult::TimedOut : EventResult::Failed});
    }
}

void BackgroundWorkers::settle_idle(Record& record) {
    if (record.info.state == WorkerState::Running && record.items.is_empty())
        arm_idle_timer(record);
    else
        record.idle_timer = nullptr;
}

void BackgroundWorkers::arm_idle_timer(Record& record) {
    auto extension = record.info.extension;
    record.idle_timer = Core::Timer::create_single_shot(m_limits.idle_timeout, [this, extension] { stop(extension); });
    record.idle_timer->start();
}

void BackgroundWorkers::retire(Record& record, bool forcefully) {
    record.idle_timer = nullptr;
    record.start_timer = nullptr;
    record.stable_timer = nullptr;
    record.wanted = false;
    if (!record.agent.has_value())
        return;
    auto agent = *record.agent;
    m_by_agent.remove(agent);
    record.agent = {};
    // Whatever the worker's context was in the middle of ends with it, and a replacement never inherits it.
    MessageRouter::the().worker_ended(agent, record.info.extension);
    auto process = move(record.process);
    auto pid = record.info.pid;
    WorkerAgentManager::the().close_extension_worker(agent);
    retire_process(record.info.extension, pid, move(process), forcefully);
    did_change(record, WorkerState::Stopping);
}

void BackgroundWorkers::retire_process(String const& extension, int pid, WeakPtr<WebView::WebContentClient> process,
                                       bool forcefully) {
    if (pid <= 0)
        return;
    if (forcefully)
        (void)Core::Process::terminate_process(pid, Core::Process::TerminationMode::Forceful);
    auto retiring = make<Retiring>();
    retiring->extension = extension;
    retiring->pid = pid;
    retiring->process = move(process);
    auto& entry = *retiring;
    // A process that was asked to close and does not is killed after the grace period.
    entry.kill = Core::Timer::create_single_shot(m_limits.close_grace, [pid] {
        if (process_exists(pid))
            (void)Core::Process::terminate_process(pid, Core::Process::TerminationMode::Forceful);
    });
    entry.kill->start();
    entry.poll = Core::Timer::create_repeating(exit_poll_interval, [this, &entry] {
        if (!process_exists(entry.pid) && !entry.process.strong_ref())
            did_retire(entry);
    });
    entry.poll->start();
    m_retiring.append(move(retiring));
}

bool BackgroundWorkers::is_retiring(String const& extension) const {
    return any_of(m_retiring, [&](auto const& entry) { return entry->extension == extension; });
}

void BackgroundWorkers::did_retire(Retiring& entry) {
    auto extension = entry.extension;
    auto index = m_retiring.find_first_index_if([&](auto const& other) { return other.ptr() == &entry; });
    if (!index.has_value())
        return;
    // The timer that is running this cannot be destroyed under it.
    auto done = m_retiring.take(*index);
    Core::deferred_invoke([done = move(done)] {});

    if (is_retiring(extension))
        return;
    auto found = m_records.get(extension);
    if (!found.has_value() || (*found)->agent.has_value())
        return;
    auto& record = **found;
    if (record.wanted) {
        (void)launch(record);
        return;
    }
    // Not to start again: it is stopped now that its process is gone.
    record.info.pid = 0;
    did_change(record, WorkerState::Stopped);
}

ErrorOr<void> BackgroundWorkers::wake(String const& extension) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return Error::from_string_literal("The extension has no worker");
    auto& record = **found;
    if (record.agent.has_value())
        return {};
    if (MonotonicTime::now() < record.blocked_until)
        return Error::from_string_literal("The extension's worker keeps ending, and is not started again yet");
    record.wanted = true;
    return launch(record);
}

Optional<Web::HTML::WorkerAgentId> BackgroundWorkers::current_agent(String const& extension, u64& generation) const {
    auto found = m_records.get(extension);
    if (!found.has_value() || !(*found)->agent.has_value())
        return {};
    generation = (*found)->info.generation;
    return (*found)->agent;
}

void BackgroundWorkers::stop(String const& extension) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return;
    auto& record = **found;
    finish_all(record);
    retire(record, false);
    // Nothing running: nothing to wait for.
    if (!record.agent.has_value() && !is_retiring(extension) && record.info.state != WorkerState::Stopped) {
        record.info.pid = 0;
        did_change(record, WorkerState::Stopped);
    }
}

void BackgroundWorkers::revoke(String const& extension, u64 floor) {
    auto& current = m_floors.ensure(extension, [] { return 0; });
    current = max(current, floor);
    auto old = m_records.take(extension);
    if (!old.has_value())
        return;
    // A kill, not a request: whatever the worker is running stops at once, and nothing it left behind can run.
    auto& record = **old;
    finish_all(record);
    retire(record, true);
    record.info.pid = 0;
    did_change(record, WorkerState::Stopped);
}

void BackgroundWorkers::stop_all() {
    // The browser is going away: every process is killed now, and nothing is told or waited for.
    for (auto& entry : m_records) {
        entry.value->items.clear();
        if (entry.value->agent.has_value() && entry.value->info.pid > 0)
            (void)Core::Process::terminate_process(entry.value->info.pid, Core::Process::TerminationMode::Forceful);
        if (entry.value->agent.has_value())
            WorkerAgentManager::the().close_extension_worker(*entry.value->agent);
    }
    for (auto& entry : m_retiring)
        (void)Core::Process::terminate_process(entry->pid, Core::Process::TerminationMode::Forceful);
    m_records.clear();
    m_by_agent.clear();
    m_retiring.clear();
    // Nothing is told once the browser is going, and what was revoked is only revoked for the bridge that revoked it.
    m_notifications.clear();
    m_floors.clear();
}

void BackgroundWorkers::set_limits(WorkerLimits limits) {
    m_limits = limits;
    // What is pending is bounded by the new limits from this moment, as an idle worker is.
    for (auto& entry : m_records) {
        for (auto& item : entry.value->items)
            arm_item_timer(*entry.value, item.key, *item.value);
        settle_idle(*entry.value);
    }
}

Optional<Web::HTML::WorkerAgentId> BackgroundWorkers::agent(String const& extension) const {
    auto found = m_records.get(extension);
    return found.has_value() ? (*found)->agent : Optional<Web::HTML::WorkerAgentId>{};
}

Optional<WorkerInfo> BackgroundWorkers::info(String const& extension) const {
    if (auto found = m_records.get(extension); found.has_value())
        return (*found)->info;
    return {};
}

void BackgroundWorkers::did_change(Record& record, WorkerState state) {
    if (record.info.state == state)
        return;
    record.info.state = state;
    notify({.extension = record.info.extension, .generation_or_event = record.info.generation, .state = state});
}

void BackgroundWorkers::notify(Notification notification) {
    m_notifications.append(move(notification));
    if (m_delivery_scheduled || m_delivering)
        return;
    m_delivery_scheduled = true;
    Core::deferred_invoke([this] {
        m_delivery_scheduled = false;
        deliver();
    });
}

void BackgroundWorkers::withdraw(u64 event_id) {
    m_notifications.remove_all_matching(
        [&](Notification const& entry) { return entry.is_event && entry.generation_or_event == event_id; });
}

void BackgroundWorkers::deliver() {
    if (m_delivering)
        return;
    m_delivering = true;
    // What a callback causes is queued behind what is already waiting, and is delivered in this same turn.
    while (!m_notifications.is_empty()) {
        auto notification = m_notifications.take_first();
        if (notification.is_event && m_event_observer)
            m_event_observer(notification.extension, notification.generation_or_event, notification.result);
        else if (!notification.is_event && m_observer)
            m_observer(notification.extension, notification.generation_or_event, notification.state);
    }
    m_delivering = false;
}

} // namespace Elaris::Extensions
