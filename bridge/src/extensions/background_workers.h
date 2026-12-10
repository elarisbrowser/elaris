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

// Limits a host can configure. All of them are bounds: nothing waits on a worker for longer than these say.
struct WorkerLimits {
    // A worker with nothing outstanding for this long is ended; the next event starts it again.
    AK::Duration idle_timeout{AK::Duration::from_seconds(30)};
    // An event, or a hold on the worker, that is not finished by then ends the worker. As in Chromium, five minutes.
    AK::Duration event_timeout{AK::Duration::from_seconds(300)};
    // A worker whose script has not run by then is ended, and counts as a failure.
    AK::Duration start_timeout{AK::Duration::from_seconds(30)};
    // How long a process is asked to close before it is killed.
    AK::Duration close_grace{AK::Duration::from_milliseconds(500)};
    // After an unexpected end, the worker is not started again for this long, doubling with each further one up to
    // `restart_backoff_max`. An event in that time is refused, so a worker that cannot run does not loop.
    AK::Duration restart_backoff{AK::Duration::from_seconds(1)};
    AK::Duration restart_backoff_max{AK::Duration::from_seconds(60)};
    // A worker that has run this long without ending unexpectedly is trusted again: its failures are forgotten.
    AK::Duration stable_after{AK::Duration::from_seconds(10)};
};

// The events the browser process can send a worker. The numbers are the protocol with the worker process, which turns
// them into the events of its own global scope and refuses any other. Typed events with a payload (runtime messages,
// alarms, tabs, storage) extend this list and carry theirs beside the kind.
enum class ExtensionEvent : u8 {
    Install = 0,
    Activate = 1,
    // chrome.runtime.onInstalled, with its details as JSON, and chrome.runtime.onStartup. Events the extension's own
    // listeners hear of, not events of the service worker global scope.
    RuntimeInstalled = 2,
    RuntimeStartup = 3,
    ActionClicked = 4,
    TabsActivated = 5,
    TabsUpdated = 6,
    TabsRemoved = 7,
    WindowsFocusChanged = 8,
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
    // extension's own package. Refused for a generation below the extension's revocation floor. An earlier worker's
    // process is closed first, and the new one starts once it is gone: there is one process per extension at a time.
    ErrorOr<void> start(String const& extension, u64 generation, URL::URL script_url, Web::HTML::WorkerType);
    // Ends the process but keeps the registration, so a later event can start it again.
    void stop(String const& extension);
    // Ends the process and forgets the registration, and refuses every start below `floor` from now on.
    void revoke(String const& extension, u64 floor);

    // Sends the registered worker an event, starting it first if it is not running. Events sent before the worker can
    // take them wait, in order. Returns the id the answer comes back under. Refused for an extension with no
    // registration (which includes one that was revoked: nothing restarts it) and for one whose worker keeps ending
    // unexpectedly, until its backoff is over.
    // `payload` is JSON the browser process made, for the kinds that carry details, and empty for the others.
    ErrorOr<u64> dispatch(String const& extension, ExtensionEvent, String const& payload = {});

    using EventObserver = Function<void(String const& extension, u64 event_id, EventResult)>;
    void set_event_observer(EventObserver observer) {
        m_event_observer = move(observer);
    }

    // A hold keeps a running worker from going idle while the browser does work on its behalf, such as answering an
    // asynchronous extension API call. It is bounded by `event_timeout` like an event; a worker that is still held then
    // is ended. Fails if the worker is not starting or running.
    ErrorOr<u64> acquire_hold(String const& extension);
    void release_hold(String const& extension, u64 hold);

    // Starts the registered worker if it has no process, for a message that needs it. Nothing is sent: the worker takes
    // what is waiting for it once its script has run. Refused, like an event, for an extension with no worker or one
    // that is backing off.
    ErrorOr<void> wake(String const& extension);
    // The agent of the extension's current worker, once it has a process, and the generation it runs under.
    Optional<Web::HTML::WorkerAgentId> current_agent(String const& extension, u64& generation) const;

    // Ends every worker at once, as the browser does when it shuts down.
    void stop_all();

    Optional<WorkerInfo> info(String const& extension) const;
    // The engine's ID for the extension's current worker, for the tests that speak as a worker.
    Optional<Web::HTML::WorkerAgentId> agent(String const& extension) const;

  private:
    // Something the worker has to be kept for: an event, or a hold. Each is bounded by its own timer.
    struct Item {
        AK_ALLOC_WITH_KMALLOC;
        bool is_event{false};
        // Events only: whether the worker has been sent it. Until then it waits for a process.
        bool sent{false};
        ExtensionEvent kind{ExtensionEvent::Install};
        String payload;
        RefPtr<Core::Timer> timer;
    };

    struct Record {
        AK_ALLOC_WITH_KMALLOC;
        WorkerInfo info;
        URL::URL script_url;
        Web::HTML::WorkerType type{Web::HTML::WorkerType::Classic};
        Optional<Web::HTML::WorkerAgentId> agent;
        WeakPtr<WebView::WebContentClient> process;
        RefPtr<Core::Timer> idle_timer;
        RefPtr<Core::Timer> start_timer;
        RefPtr<Core::Timer> stable_timer;
        // The wish to have a process, which waits for the old one to be gone.
        bool wanted{false};
        HashMap<u64, NonnullOwnPtr<Item>> items;
        Vector<u64> queue;
        // Unexpected ends in a row, and when the next start is allowed.
        u32 failures{0};
        MonotonicTime blocked_until;
    };

    // A process that was told to go and has not yet been seen to be gone.
    struct Retiring {
        AK_ALLOC_WITH_KMALLOC;
        String extension;
        int pid{0};
        WeakPtr<WebView::WebContentClient> process;
        RefPtr<Core::Timer> poll;
        RefPtr<Core::Timer> kill;
    };

    ErrorOr<void> launch(Record&);
    void send_queued(Record&);
    void did_change(Record&, WorkerState);
    void arm_idle_timer(Record&);
    void handle(Web::HTML::WorkerAgentId, int event);
    // Gives the record's process up: closes it, and kills it after the grace period (at once if `forcefully`).
    void retire(Record&, bool forcefully);
    void retire_process(String const& extension, int pid, WeakPtr<WebView::WebContentClient>, bool forcefully);
    void did_retire(Retiring&);
    bool is_retiring(String const& extension) const;
    // The worker ended without being told to: remember it, and back off.
    void did_end_unexpectedly(Record&);
    void did_finish_event(Web::HTML::WorkerAgentId, u64 event_id, bool dispatched);
    void time_out(String const& extension, u64 item);
    // Answers every event the worker was to have taken: `Failed`, except the one whose own deadline passed.
    void finish_all(Record&, Optional<u64> expired = {});
    void settle_idle(Record&);
    void arm_item_timer(Record&, u64 id, Item&);

    // What the host is told is told once the transition that caused it is over, on the owner's loop and in order, so a
    // host that answers by revoking or stopping the worker cannot pull its record out from under the code that is
    // still using it.
    struct Notification {
        bool is_event{false};
        String extension;
        u64 generation_or_event{0};
        WorkerState state{WorkerState::Stopped};
        EventResult result{EventResult::Failed};
    };
    void notify(Notification);
    // An event whose rejection is returned to the caller is not also answered.
    void withdraw(u64 event_id);
    void deliver();

    HashMap<String, NonnullOwnPtr<Record>> m_records;
    HashMap<Web::HTML::WorkerAgentId, String> m_by_agent;
    HashMap<String, u64> m_floors;
    Vector<NonnullOwnPtr<Retiring>> m_retiring;
    WorkerLimits m_limits;
    Observer m_observer;
    EventObserver m_event_observer;
    Vector<Notification> m_notifications;
    bool m_delivery_scheduled{false};
    bool m_delivering{false};
    u64 m_next_id{0};
    bool m_observing{false};
};

} // namespace Elaris::Extensions
