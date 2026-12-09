#include "background_workers.h"

#include <AK/NeverDestroyed.h>

#include <LibCore/EventLoop.h>
#include <LibCore/Process.h>
#include <LibWebView/Application.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WorkerAgentManager.h>

namespace Elaris::Extensions {

using WebView::WorkerAgentManager;

BackgroundWorkers& BackgroundWorkers::the() {
    static NeverDestroyed<BackgroundWorkers> workers;
    return *workers;
}

ErrorOr<void> BackgroundWorkers::start(String const& extension, u64 generation, URL::URL script_url,
                                       Web::HTML::WorkerType type) {
    if (auto floor = m_floors.get(extension); floor.has_value() && generation < *floor)
        return Error::from_string_literal("The extension was revoked after this generation");

    // One worker per extension: a newer registration takes the place of the one running. The old process closes first
    // and the new one starts shortly after: started in the same turn, it never came up.
    auto replaces = false;
    if (auto existing = m_records.get(extension); existing.has_value()) {
        end_process(**existing, false);
        replaces = true;
    }

    auto record = make<Record>();
    record->info.extension = extension;
    record->info.generation = generation;
    record->script_url = move(script_url);
    record->type = type;
    auto& stored = *record;
    m_records.set(extension, move(record));
    if (!replaces)
        return launch(stored);
    stored.restart_timer =
        Core::Timer::create_single_shot(AK::Duration::from_milliseconds(100), [this, extension, generation] {
            auto found = m_records.get(extension);
            if (found.has_value() && (*found)->info.generation == generation && !(*found)->agent.has_value() &&
                (*found)->info.starts == 0)
                (void)launch(**found);
        });
    stored.restart_timer->start();
    return {};
}

ErrorOr<void> BackgroundWorkers::launch(Record& record) {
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
    if (started.is_error())
        return started.release_error();
    record.agent = started.value().agent_id;
    record.process = started.value().process->make_weak_ptr<WebView::WebContentClient>();
    record.info.pid = started.value().process->pid();
    ++record.info.starts;
    m_by_agent.set(started.value().agent_id, record.info.extension);
    did_change(record, WorkerState::Starting);
    return {};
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
        if (record.info.state == WorkerState::Starting) {
            did_change(record, WorkerState::Running);
            if (record.pending_events.is_empty())
                arm_idle_timer(record);
        }
        break;
    case Event::ScriptFailed:
    case Event::Closed:
    case Event::Died:
        m_by_agent.remove(agent);
        record.agent = {};
        record.process = nullptr;
        record.info.pid = 0;
        record.idle_timer = nullptr;
        finish_events(record, EventResult::Failed);
        did_change(record, WorkerState::Stopped);
        break;
    }
}

void BackgroundWorkers::arm_idle_timer(Record& record) {
    auto extension = record.info.extension;
    record.idle_timer = Core::Timer::create_single_shot(m_limits.idle_timeout, [this, extension] { stop(extension); });
    record.idle_timer->start();
}

ErrorOr<u64> BackgroundWorkers::dispatch(String const& extension, ExtensionEvent event) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return Error::from_string_literal("The extension has no worker");
    auto& record = **found;
    if (record.restart_timer && record.restart_timer->is_active())
        return Error::from_string_literal("The extension's worker is being replaced");
    if (!record.agent.has_value())
        TRY(launch(record));
    auto event_id = ++m_next_event_id;
    if (!WorkerAgentManager::the().dispatch_extension_event(*record.agent, event_id, static_cast<u8>(event)))
        return Error::from_string_literal("The extension's worker cannot take events");
    // An event keeps the worker alive until it is answered, and an answer that never comes ends the worker.
    record.idle_timer = nullptr;
    record.pending_events.set(event_id);
    if (!record.event_timer) {
        record.event_timer =
            Core::Timer::create_single_shot(m_limits.event_timeout, [this, extension] { time_out_events(extension); });
        record.event_timer->start();
    }
    return event_id;
}

void BackgroundWorkers::did_finish_event(Web::HTML::WorkerAgentId agent, u64 event_id, bool dispatched) {
    auto extension = m_by_agent.get(agent);
    if (!extension.has_value())
        return;
    auto found = m_records.get(*extension);
    // An answer for an event this worker was not sent, or sent before it was restarted, or a second answer, is ignored.
    if (!found.has_value() || !(*found)->pending_events.remove(event_id))
        return;
    auto& record = **found;
    if (m_event_observer)
        m_event_observer(record.info.extension, event_id, dispatched ? EventResult::Dispatched : EventResult::Failed);
    if (record.pending_events.is_empty()) {
        record.event_timer = nullptr;
        if (record.info.state == WorkerState::Running)
            arm_idle_timer(record);
    }
}

void BackgroundWorkers::finish_events(Record& record, EventResult result) {
    record.event_timer = nullptr;
    auto pending = move(record.pending_events);
    if (!m_event_observer)
        return;
    for (auto event_id : pending)
        m_event_observer(record.info.extension, event_id, result);
}

void BackgroundWorkers::time_out_events(String const& extension) {
    auto found = m_records.get(extension);
    if (!found.has_value())
        return;
    auto& record = **found;
    auto pending = move(record.pending_events);
    record.event_timer = nullptr;
    // A worker that does not answer is not waited for: it is ended, and the next event starts it again.
    end_process(record, true);
    if (m_event_observer)
        for (auto event_id : pending)
            m_event_observer(extension, event_id, EventResult::TimedOut);
}

void BackgroundWorkers::end_process(Record& record, bool forcefully) {
    record.idle_timer = nullptr;
    finish_events(record, EventResult::Failed);
    if (!record.agent.has_value())
        return;
    if (forcefully) {
        if (auto process = record.process.strong_ref())
            (void)Core::Process::terminate_process(process->pid(), Core::Process::TerminationMode::Forceful);
    }
    auto agent = *record.agent;
    m_by_agent.remove(agent);
    record.agent = {};
    record.process = nullptr;
    record.info.pid = 0;
    WorkerAgentManager::the().close_extension_worker(agent);
    did_change(record, WorkerState::Stopped);
}

void BackgroundWorkers::stop(String const& extension) {
    if (auto found = m_records.get(extension); found.has_value())
        end_process(**found, false);
}

void BackgroundWorkers::revoke(String const& extension, u64 floor) {
    auto& current = m_floors.ensure(extension, [] { return 0; });
    current = max(current, floor);
    auto found = m_records.get(extension);
    if (!found.has_value())
        return;
    // A kill, not a request: whatever the worker is running stops at once, and nothing it left behind can run.
    end_process(**found, true);
    m_records.remove(extension);
}

void BackgroundWorkers::stop_all() {
    for (auto& entry : m_records)
        end_process(*entry.value, false);
    m_records.clear();
}

void BackgroundWorkers::set_limits(WorkerLimits limits) {
    m_limits = limits;
    for (auto& entry : m_records) {
        auto& record = *entry.value;
        if (record.info.state == WorkerState::Running && record.pending_events.is_empty())
            arm_idle_timer(record);
    }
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
    if (m_observer)
        m_observer(record.info.extension, record.info.generation, state);
}

} // namespace Elaris::Extensions
