#pragma once

#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <AK/NonnullRefPtr.h>
#include <AK/RefPtr.h>
#include <AK/String.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <AK/WeakPtr.h>
#include <AK/kmalloc.h>

#include <LibCore/Timer.h>
#include <LibURL/URL.h>
#include <LibWebCommon/HTML/WorkerAgentForward.h>
#include <LibWebCommon/HTML/WorkerTypes.h>
#include <LibWebView/Forward.h>

namespace Elaris::Extensions {

enum class WorkerState : u8 {
    // No process. Either never started, ended when it went idle, closed itself, or lost.
    Stopped,
    // The process and thread are launched; the script has not finished running.
    Starting,
    // The script ran; the worker can take events.
    Running,
    // Asked to close; not yet gone.
    Stopping,
};

// Limits a host can configure. A worker that has had no event for `idle_timeout` is ended, and so is one whose event
// has gone unanswered for `event_timeout`; either way the next event starts it again.
struct WorkerLimits {
    AK::Duration idle_timeout{AK::Duration::from_seconds(30)};
    AK::Duration event_timeout{AK::Duration::from_seconds(300)};
};

// The events the browser process can send a worker. The numbers are the protocol with the worker process, which turns
// them into the events of its own global scope and refuses any other. Typed events with a payload (runtime messages,
// alarms, tabs, storage) extend this list and carry theirs beside the kind.
enum class ExtensionEvent : u8 {
    Install = 0,
    Activate = 1,
};

enum class EventResult : u8 {
    // The worker could not take the event.
    Failed,
    // The worker dispatched it.
    Dispatched,
    // The worker did not answer in time and was ended.
    TimedOut,
};

// What the browser process knows about an extension's background service worker. It is the only registration there is:
// nothing the worker, a page or a renderer says creates, changes or revives one. Identity (extension, origin, process,
// generation) is made here when the worker is started and never read back from the worker.
struct WorkerInfo {
    String extension;
    u64 generation{0};
    WorkerState state{WorkerState::Stopped};
    // The process that runs the worker; 0 when there is none.
    int pid{0};
    // How many times a process has been started for it.
    u64 starts{0};
};

class BackgroundWorkers {
  public:
    static BackgroundWorkers& the();

    // Called when a worker changes state, with the generation it runs under.
    using Observer = Function<void(String const& extension, u64 generation, WorkerState)>;
    void set_observer(Observer observer) {
        m_observer = move(observer);
    }
    // The new limits apply to the workers running now as well: an idle one is timed from this moment.
    void set_limits(WorkerLimits limits);
    WorkerLimits const& limits() const {
        return m_limits;
    }

    // Registers the extension's worker, replacing any earlier one, and starts it. `script_url` must be a file of the
    // extension's own package. Refused for a generation below the extension's revocation floor.
    ErrorOr<void> start(String const& extension, u64 generation, URL::URL script_url, Web::HTML::WorkerType);
    // Ends the process but keeps the registration, so a later event can start it again.
    void stop(String const& extension);
    // Ends the process and forgets the registration, and refuses every start below `floor` from now on.
    void revoke(String const& extension, u64 floor);

    // Sends the registered worker an event, starting it first if it is not running; the event is held by the worker
    // until its script has run. Returns the id the answer comes back under. Refused for an extension with no
    // registration, which includes one that was revoked: nothing restarts it.
    ErrorOr<u64> dispatch(String const& extension, ExtensionEvent);

    using EventObserver = Function<void(String const& extension, u64 event_id, EventResult)>;
    void set_event_observer(EventObserver observer) {
        m_event_observer = move(observer);
    }

    // Ends every worker, as the browser does when it shuts down.
    void stop_all();

    Optional<WorkerInfo> info(String const& extension) const;

  private:
    struct Record {
        AK_ALLOC_WITH_KMALLOC;
        WorkerInfo info;
        URL::URL script_url;
        Web::HTML::WorkerType type{Web::HTML::WorkerType::Classic};
        Optional<Web::HTML::WorkerAgentId> agent;
        WeakPtr<WebView::WebContentClient> process;
        RefPtr<Core::Timer> idle_timer;
        RefPtr<Core::Timer> restart_timer;
        // The events sent and not yet answered, by id. An id that is not here is not one the worker was sent.
        HashTable<u64> pending_events;
        RefPtr<Core::Timer> event_timer;
    };

    ErrorOr<void> launch(Record&);
    void did_change(Record&, WorkerState);
    void arm_idle_timer(Record&);
    void handle(Web::HTML::WorkerAgentId, int event);
    void end_process(Record&, bool forcefully);
    void did_finish_event(Web::HTML::WorkerAgentId, u64 event_id, bool dispatched);
    void time_out_events(String const& extension);
    void finish_events(Record&, EventResult);

    HashMap<String, NonnullOwnPtr<Record>> m_records;
    HashMap<Web::HTML::WorkerAgentId, String> m_by_agent;
    HashMap<String, u64> m_floors;
    WorkerLimits m_limits;
    Observer m_observer;
    EventObserver m_event_observer;
    u64 m_next_event_id{0};
    bool m_observing{false};
};

} // namespace Elaris::Extensions
