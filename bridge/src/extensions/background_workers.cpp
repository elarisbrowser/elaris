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
        did_change(record, WorkerState::Stopped);
        break;
    }
}

void BackgroundWorkers::arm_idle_timer(Record& record) {
    auto extension = record.info.extension;
    record.idle_timer = Core::Timer::create_single_shot(m_limits.idle_timeout, [this, extension] { stop(extension); });
    record.idle_timer->start();
}

void BackgroundWorkers::end_process(Record& record, bool forcefully) {
    record.idle_timer = nullptr;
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
