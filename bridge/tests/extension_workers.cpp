// Runs extension background service workers against the real engine: a classic and a module worker load from the
// package through the browser process, run under the extension's origin in a process of their own, are told apart from
// each other, stop when they go idle and when the extension is revoked, and are never started again below the
// revocation floor.
//
// There is no page. A worker reports by fetching `/report?...` from its own package, which the resource provider sees
// as a request from the origin the browser process holds for that worker.

#include <elaris_ladybird.h>

#include <algorithm>
#include <chrono>
#include <csignal>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <limits>
#include <map>
#include <string>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

#include "dev_options.h"
#include "private_session.h"

namespace {

constexpr char const* extension_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
constexpr char const* extension_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
constexpr char const* script_policy = "script-src 'self'; object-src 'self'";

struct Ask {
    std::string url;
    bool has_initiator;
    std::string initiator;
};

struct Worker {
    std::string extension;
    uint64_t generation;
    uint32_t state;
};

// The package files the provider has, by URL, and what it was asked for.
struct Provider {
    struct File {
        std::string type;
        std::string body;
        // Served only to a worker or page of this extension; anything else is refused, as a policy that does not expose
        // a file would.
        std::string private_to;
    };
    std::map<std::string, File> files;
    std::vector<Ask> asks;
    std::string headers;

    unsigned reports(std::string_view needle) const {
        unsigned count = 0;
        for (auto const& ask : asks) {
            if (ask.url.find("/report?") != std::string::npos && ask.url.find(needle) != std::string::npos)
                ++count;
        }
        return count;
    }
    std::string initiator_of(std::string_view url_part) const {
        for (auto const& ask : asks) {
            if (ask.url.find(url_part) != std::string::npos)
                return ask.has_initiator ? ask.initiator : "(user)";
        }
        return "(not asked)";
    }
};

int32_t provide(void* context, ElarisExtensionResourceRequest const* request, ElarisExtensionResource* out) {
    auto& provider = *static_cast<Provider*>(context);
    provider.asks.push_back(
        {request->url, request->has_initiator != 0, request->has_initiator ? request->initiator_origin : ""});
    std::string url = request->url;
    if (url.find("/report?") != std::string::npos) {
        out->headers_json = R"([["Content-Type","text/plain"]])";
        out->body = reinterpret_cast<uint8_t const*>("ok");
        out->body_len = 2;
        return 0;
    }
    auto file = provider.files.find(url);
    if (file == provider.files.end())
        return 1;
    if (!file->second.private_to.empty() &&
        (!request->has_initiator ||
         std::string(request->initiator_origin) != "chrome-extension://" + file->second.private_to))
        return 1;
    provider.headers = std::string(R"([["Content-Type",")") + file->second.type + R"("],["Content-Security-Policy",")" +
                       script_policy + R"("]])";
    out->headers_json = provider.headers.c_str();
    out->body = reinterpret_cast<uint8_t const*>(file->second.body.data());
    out->body_len = file->second.body.size();
    return 0;
}

struct Answer {
    std::string extension;
    uint64_t event_id;
    int32_t result;
};

struct Events {
    std::vector<Worker> workers;
    std::vector<Answer> answers;
};

void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    if (event->kind == ELARIS_LADYBIRD_EXTENSION_EVENT)
        events.answers.push_back({event->text ? event->text : "", event->request_id, event->value});
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_WORKER)
        events.workers.push_back(
            {event->text ? event->text : "", event->request_id, static_cast<uint32_t>(event->value)});
}

bool check(int32_t result, char const* operation) {
    if (result == 0)
        return true;
    std::cerr << operation << " failed: " << elaris_ladybird_last_error() << '\n';
    return false;
}

bool fail(std::string const& what) {
    std::cerr << "FAIL: " << what << '\n';
    return false;
}

template <typename Done> bool wait_until(ElarisLadybird* bridge, std::chrono::milliseconds limit, Done done) {
    auto deadline = std::chrono::steady_clock::now() + limit;
    while (!done()) {
        if (std::chrono::steady_clock::now() > deadline)
            return false;
        if (elaris_ladybird_pump(bridge) != 0)
            return false;
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return true;
}

std::string url_of(char const* extension, char const* path) {
    return std::string("chrome-extension://") + extension + "/" + path;
}

ElarisExtensionWorkerInfo info_of(ElarisLadybird* bridge, char const* extension) {
    ElarisExtensionWorkerInfo info{};
    if (elaris_ladybird_extension_worker_info(bridge, extension, &info) != 0)
        info = {};
    return info;
}

bool process_is_gone(ElarisLadybird* bridge, int pid) {
    return wait_until(bridge, std::chrono::seconds(5), [&] { return kill(pid, 0) != 0 && errno == ESRCH; });
}

constexpr char const* extension_c = "cccccccccccccccccccccccccccccccc";
constexpr char const* extension_d = "dddddddddddddddddddddddddddddddd";
constexpr char const* extension_e = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
constexpr char const* extension_f = "ffffffffffffffffffffffffffffffff";
constexpr char const* extension_g = "gggggggggggggggggggggggggggggggg";

// The defaults the tests restore, with short recovery times so that waiting out a backoff is quick.
ElarisExtensionWorkerLimits default_limits() {
    return {30000, 300000, 30000, 500, 400, 1600, 10000};
}

bool set_limits(ElarisLadybird* bridge, ElarisExtensionWorkerLimits limits) {
    return check(elaris_ladybird_set_extension_worker_limits(bridge, &limits), "set limits");
}

struct Fixture {
    ElarisLadybird* bridge;
    Provider& provider;
    Events& events;

    bool start(char const* extension, uint64_t generation, char const* script, bool module) {
        return check(elaris_ladybird_extension_worker_start(bridge, extension, generation,
                                                            url_of(extension, script).c_str(), module),
                     "start worker");
    }
    bool answered(uint64_t event_id, int32_t result) {
        return wait_until(bridge, std::chrono::seconds(10),
                          [&] {
                              for (auto const& answer : events.answers) {
                                  if (answer.event_id == event_id)
                                      return true;
                              }
                              return false;
                          }) &&
               std::any_of(events.answers.begin(), events.answers.end(), [&](Answer const& answer) {
                   return answer.event_id == event_id && answer.result == result;
               });
    }
    bool running(char const* extension) {
        if (wait_until(bridge, std::chrono::seconds(20),
                       [&] { return info_of(bridge, extension).state == ELARIS_EXTENSION_WORKER_RUNNING; }))
            return true;
        // What the browser process knew, to say why a worker did not come up.
        auto info = info_of(bridge, extension);
        std::cerr << "  worker " << extension << ": state " << info.state << ", pid " << info.pid << ", starts "
                  << info.starts << '\n';
        for (auto const& ask : provider.asks)
            std::cerr << "  asked: " << ask.url << " as " << (ask.has_initiator ? ask.initiator : "(user)") << '\n';
        for (auto const& worker : events.workers)
            std::cerr << "  state event: " << worker.extension << " generation " << worker.generation << " -> "
                      << worker.state << '\n';
        return false;
    }
};

bool a_classic_worker_runs_under_the_extension_origin(Fixture& f) {
    if (!f.start(extension_a, 1, "sw.js", false) || !f.running(extension_a))
        return fail("the classic worker did not start");
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("classic=7") > 0; }))
        return fail("the classic worker did not report, or did not import its script");
    auto origin = std::string("chrome-extension://") + extension_a;
    for (auto const* part : {"sw.js", "lib.js", "classic=7"}) {
        if (f.provider.initiator_of(part) != origin && std::string(part) != "sw.js")
            return fail(std::string("a request for ") + part +
                        " was not asked as the extension: " + f.provider.initiator_of(part));
    }
    // The browser process holds the worker's origin; the worker's own view of it must match.
    if (f.provider.reports("origin=chrome-extension") == 0 ||
        f.provider.reports("scope=ServiceWorkerGlobalScope") == 0 || f.provider.reports("secure=true") == 0)
        return fail("the worker's global scope, origin or secure context was not what the browser gave it");
    auto info = info_of(f.bridge, extension_a);
    if (info.pid <= 0 || info.pid == getpid())
        return fail("the worker has no process of its own");
    if (info.generation != 1 || info.starts != 1)
        return fail("the worker's record is not what was started");
    return true;
}

bool a_module_worker_loads_its_imports_from_the_package(Fixture& f) {
    if (!f.start(extension_b, 1, "module.js", true) || !f.running(extension_b))
        return fail("the module worker did not start");
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("module=dep") > 0; }))
        return fail("the module worker did not import its dependency");
    if (f.provider.initiator_of("dep.js") != std::string("chrome-extension://") + extension_b)
        return fail("the import was not asked as the extension");
    return true;
}

bool two_extensions_have_separate_processes_and_cannot_reach_each_other(Fixture& f) {
    auto a = info_of(f.bridge, extension_a);
    auto b = info_of(f.bridge, extension_b);
    if (a.pid <= 0 || b.pid <= 0 || a.pid == b.pid)
        return fail("two extensions share a worker process");
    // A's worker asked for a file B keeps to itself, under A's origin, and the provider's policy refused it.
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("peek=blocked") > 0; }))
        return fail("a worker could read another extension's private file, or did not try");
    if (f.provider.reports("peek=read") > 0)
        return fail("a worker read another extension's private file");
    return true;
}

bool a_worker_that_goes_idle_stops_and_leaves_no_process(Fixture& f) {
    auto limits = default_limits();
    limits.idle_ms = 300;
    if (!set_limits(f.bridge, limits))
        return false;
    auto before = info_of(f.bridge, extension_a);
    if (!f.start(extension_a, 2, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start again");
    auto second = info_of(f.bridge, extension_a);
    if (!wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return info_of(f.bridge, extension_a).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("an idle worker was not ended");
    if (info_of(f.bridge, extension_a).pid != 0 || !process_is_gone(f.bridge, second.pid))
        return fail("the idle worker's process is still there");
    if (second.pid == before.pid)
        return fail("a restart reused the old process");
    return set_limits(f.bridge, default_limits());
}

bool events_reach_the_worker_and_wake_it_when_it_is_stopped(Fixture& f) {
    if (info_of(f.bridge, extension_a).state != ELARIS_EXTENSION_WORKER_STOPPED)
        return fail("the worker was running before the event");
    auto starts = info_of(f.bridge, extension_a).starts;
    uint64_t install = 0;
    if (!check(
            elaris_ladybird_extension_event_dispatch(f.bridge, extension_a, ELARIS_EXTENSION_EVENT_INSTALL, &install),
            "dispatch to a stopped worker"))
        return false;
    if (!f.answered(install, ELARIS_EXTENSION_EVENT_DISPATCHED) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("event=install") > 0; }))
        return fail("the event did not reach a worker started for it");
    if (info_of(f.bridge, extension_a).starts != starts + 1 || info_of(f.bridge, extension_a).generation != 2)
        return fail("the event did not start the registered worker once");
    uint64_t activate = 0;
    if (!check(
            elaris_ladybird_extension_event_dispatch(f.bridge, extension_a, ELARIS_EXTENSION_EVENT_ACTIVATE, &activate),
            "dispatch to a running worker") ||
        !f.answered(activate, ELARIS_EXTENSION_EVENT_DISPATCHED) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("event=activate") > 0; }))
        return fail("the event did not reach the running worker");
    if (info_of(f.bridge, extension_a).starts != starts + 1)
        return fail("an event restarted a running worker");
    return true;
}

bool malformed_and_unregistered_events_are_refused(Fixture& f) {
    uint64_t id = 0;
    if (elaris_ladybird_extension_event_dispatch(f.bridge, extension_a, 99, &id) == 0)
        return fail("an event of an unknown kind was sent");
    if (elaris_ladybird_extension_event_dispatch(f.bridge, "cccccccccccccccccccccccccccccccc",
                                                 ELARIS_EXTENSION_EVENT_INSTALL, &id) == 0)
        return fail("an event was sent to an extension with no worker");
    if (elaris_ladybird_extension_event_dispatch(f.bridge, "not-an-extension", ELARIS_EXTENSION_EVENT_INSTALL, &id) ==
        0)
        return fail("an event was sent to a name that is not an extension");
    if (elaris_ladybird_extension_event_dispatch(f.bridge, extension_a, ELARIS_EXTENSION_EVENT_INSTALL, nullptr) == 0)
        return fail("an event was sent with nowhere to say its id");
    return true;
}

bool revoking_kills_the_worker_and_refuses_a_restart(Fixture& f) {
    if (!f.start(extension_a, 3, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start before the revocation");
    auto pid = info_of(f.bridge, extension_a).pid;
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_a, 5), "revoke"))
        return false;
    if (!process_is_gone(f.bridge, pid))
        return fail("the revoked worker's process is still running");
    if (elaris_ladybird_extension_worker_info(f.bridge, extension_a, nullptr) == 0 ||
        elaris_ladybird_extension_worker_start(f.bridge, extension_a, 4, url_of(extension_a, "sw.js").c_str(), 0) == 0)
        return fail("a worker was started below the revocation floor");
    uint64_t id = 0;
    if (elaris_ladybird_extension_event_dispatch(f.bridge, extension_a, ELARIS_EXTENSION_EVENT_INSTALL, &id) == 0)
        return fail("an event restarted a revoked worker");
    auto reports = f.provider.reports("classic=7");
    if (!f.start(extension_a, 5, "sw.js", false) || !f.running(extension_a))
        return fail("a worker could not start at the floor");
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("classic=7") > reports; }))
        return fail("the restarted worker did not run");
    return true;
}

bool a_remote_script_cannot_be_imported(Fixture& f) {
    f.provider.files[url_of(extension_b, "remote.js")] = {"text/javascript",
                                                          "import 'http://127.0.0.1:9/never.js';\n"
                                                          "fetch('/report?remote=ran');",
                                                          ""};
    auto reports = f.provider.reports("remote=ran");
    if (!f.start(extension_b, 2, "remote.js", true))
        return false;
    // The script's own policy forbids a script from anywhere else, so it never runs.
    if (!wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return info_of(f.bridge, extension_b).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("a worker that imports a remote script kept running");
    if (f.provider.reports("remote=ran") != reports)
        return fail("a worker ran after importing a remote script");
    // A module that is there and served, from another extension: it is not asked for by this worker either.
    auto sibling = url_of(extension_a, "lib.js");
    f.provider.files[url_of(extension_b, "foreign.js")] = {
        "text/javascript", "import '" + sibling + "';\nfetch('/report?foreign=ran');", ""};
    auto foreign = f.provider.reports("foreign=ran");
    if (!f.start(extension_b, 3, "foreign.js", true))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return info_of(f.bridge, extension_b).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("a worker that imports another extension's script kept running");
    if (f.provider.reports("foreign=ran") != foreign)
        return fail("a worker ran after importing another extension's script");
    // Control: the same file is served to the extension it belongs to.
    return std::any_of(f.provider.asks.begin(), f.provider.asks.end(),
                       [&](auto const& ask) {
                           return ask.url == sibling &&
                                  ask.initiator == std::string("chrome-extension://") + extension_a;
                       }) ||
           fail("the sibling script was never served to its own extension");
}

uint64_t dispatch(Fixture& f, char const* extension, uint32_t kind) {
    uint64_t id = 0;
    return elaris_ladybird_extension_event_dispatch(f.bridge, extension, kind, &id) == 0 ? id : 0;
}

// Pumps for the whole duration; false if the bridge failed to pump, so that a caller never mistakes a stopped pump for
// time passing.
bool pump_for(Fixture& f, std::chrono::milliseconds duration) {
    auto const deadline = std::chrono::steady_clock::now() + duration;
    while (std::chrono::steady_clock::now() < deadline) {
        if (elaris_ladybird_pump(f.bridge) != 0)
            return fail("the bridge stopped pumping");
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return true;
}

std::vector<int32_t> answers_for(Fixture const& f, uint64_t id) {
    std::vector<int32_t> results;
    for (auto const& answer : f.events.answers) {
        if (answer.event_id == id)
            results.push_back(answer.result);
    }
    return results;
}

unsigned running_events(Fixture const& f, char const* extension) {
    unsigned count = 0;
    for (auto const& worker : f.events.workers) {
        if (worker.extension == extension && worker.state == ELARIS_EXTENSION_WORKER_RUNNING)
            ++count;
    }
    return count;
}

bool replacing_a_running_worker_leaves_one_process_and_needs_no_delay(Fixture& f) {
    if (!f.start(extension_a, 10, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start before it was replaced");
    auto old = info_of(f.bridge, extension_a);
    // The replacement is asked for at once, with the old process still there.
    if (!f.start(extension_a, 11, "sw.js", false))
        return false;
    // The moment the new process exists, the old one is already gone: they never overlap, not even while starting.
    if (!wait_until(f.bridge, std::chrono::seconds(20), [&] {
            auto current = info_of(f.bridge, extension_a);
            return current.pid > 0 && current.pid != old.pid;
        }))
        return fail("the replacement never launched a process");
    if (kill(old.pid, 0) == 0 || errno != ESRCH)
        return fail("the replacement's process exists while the old one's still does");
    if (!f.running(extension_a))
        return fail("the replacement did not come up");
    auto now = info_of(f.bridge, extension_a);
    if (now.generation != 11 || now.pid == old.pid || now.pid <= 0)
        return fail("the replacement is not a new process under the new generation");
    if (!process_is_gone(f.bridge, old.pid))
        return fail("the replaced worker's process is still running beside the new one");
    // Negative control: events go to the worker that is there now.
    auto event = dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_ACTIVATE);
    return event != 0 && f.answered(event, ELARIS_EXTENSION_EVENT_DISPATCHED);
}

bool an_event_that_is_never_answered_ends_the_worker(Fixture& f) {
    f.provider.files[url_of(extension_c, "spin.js")] = {"text/javascript", "self.oninstall = () => { for (;;) {} };\n",
                                                        ""};
    auto limits = default_limits();
    limits.event_ms = 600;
    if (!set_limits(f.bridge, limits) || !f.start(extension_c, 1, "spin.js", false) || !f.running(extension_c))
        return fail("the spinning worker did not start");
    auto pid = info_of(f.bridge, extension_c).pid;
    auto event = dispatch(f, extension_c, ELARIS_EXTENSION_EVENT_INSTALL);
    if (event == 0 || !f.answered(event, ELARIS_EXTENSION_EVENT_TIMED_OUT))
        return fail("an event the worker never answered was not timed out");
    if (!process_is_gone(f.bridge, pid))
        return fail("the worker that did not answer is still running");
    // Negative control: a worker that answers is not touched by the same limit.
    if (!f.start(extension_b, 5, "module.js", true) || !f.running(extension_b))
        return fail("the control worker did not start");
    auto answered = dispatch(f, extension_b, ELARIS_EXTENSION_EVENT_ACTIVATE);
    if (answered == 0 || !f.answered(answered, ELARIS_EXTENSION_EVENT_DISPATCHED) ||
        !pump_for(f, std::chrono::milliseconds(900)) ||
        info_of(f.bridge, extension_b).state != ELARIS_EXTENSION_WORKER_RUNNING)
        return fail("a worker that answered was ended by the event limit");
    return set_limits(f.bridge, default_limits());
}

bool a_hold_keeps_a_worker_alive_while_the_browser_works_for_it(Fixture& f) {
    auto limits = default_limits();
    limits.idle_ms = 300;
    if (!set_limits(f.bridge, limits) || !f.start(extension_a, 12, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start");
    auto pid = info_of(f.bridge, extension_a).pid;
    uint64_t hold = 0;
    if (!check(elaris_ladybird_extension_worker_hold(f.bridge, extension_a, &hold), "hold"))
        return false;
    // Three times the idle limit, held.
    if (!pump_for(f, std::chrono::milliseconds(1000)))
        return false;
    if (info_of(f.bridge, extension_a).state != ELARIS_EXTENSION_WORKER_RUNNING ||
        info_of(f.bridge, extension_a).pid != pid)
        return fail("a held worker was ended as idle");
    if (!check(elaris_ladybird_extension_worker_release(f.bridge, extension_a, hold), "release"))
        return false;
    // Negative control: released, it goes idle like any other.
    if (!wait_until(f.bridge, std::chrono::seconds(5),
                    [&] { return info_of(f.bridge, extension_a).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("a released worker did not go idle");
    // A hold is bounded too: it cannot keep a worker for ever.
    limits.event_ms = 500;
    if (!set_limits(f.bridge, limits) || !f.start(extension_a, 13, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start for the bounded hold");
    if (!check(elaris_ladybird_extension_worker_hold(f.bridge, extension_a, &hold), "hold"))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(5),
                    [&] { return info_of(f.bridge, extension_a).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("a hold that was never released kept the worker");
    return set_limits(f.bridge, default_limits());
}

// A package for the extension that runs the same classic script as A's, with the file it imports.
void serve_script_of_a(Fixture& f, char const* extension) {
    for (auto const* path : {"sw.js", "lib.js"})
        f.provider.files[url_of(extension, path)] = f.provider.files[url_of(extension_a, path)];
}

bool a_worker_killed_from_outside_is_noticed_and_comes_back_after_its_backoff(Fixture& f) {
    if (!f.start(extension_a, 14, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start");
    auto pid = info_of(f.bridge, extension_a).pid;
    kill(pid, SIGKILL);
    if (!wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return info_of(f.bridge, extension_a).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("the loss of the worker was not noticed: state " +
                    std::to_string(info_of(f.bridge, extension_a).state) + ", pid " +
                    std::to_string(info_of(f.bridge, extension_a).pid));
    if (dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_INSTALL) != 0)
        return fail("an event started a worker that had just been lost");
    // After the backoff the next event starts it again, and what it does is seen.
    if (!pump_for(f, std::chrono::milliseconds(500)))
        return false;
    auto event = dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_ACTIVATE);
    if (event == 0 || !f.answered(event, ELARIS_EXTENSION_EVENT_DISPATCHED))
        return fail("the worker did not come back after its backoff");
    return info_of(f.bridge, extension_a).pid != pid || fail("the worker came back as the process that was killed");
}

bool a_worker_that_cannot_start_is_not_started_in_a_loop(Fixture& f) {
    // Its script does not exist, so every start fails.
    if (!f.start(extension_d, 1, "missing.js", false))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] {
            return info_of(f.bridge, extension_d).state == ELARIS_EXTENSION_WORKER_STOPPED &&
                   info_of(f.bridge, extension_d).starts == 1;
        }))
        return fail("the failed start was not noticed");
    if (running_events(f, extension_d) != 0)
        return fail("a worker with no script ran");
    if (dispatch(f, extension_d, ELARIS_EXTENSION_EVENT_INSTALL) != 0)
        return fail("an event started a worker straight after it failed to start");
    if (!pump_for(f, std::chrono::milliseconds(500)))
        return false;
    // Nothing starts it by itself: a failed worker waits for an event.
    if (info_of(f.bridge, extension_d).starts != 1)
        return fail("a failed worker was started again without an event");
    auto event = dispatch(f, extension_d, ELARIS_EXTENSION_EVENT_INSTALL);
    if (event == 0 || !f.answered(event, ELARIS_EXTENSION_EVENT_FAILED))
        return fail("an event for a worker that fails to start was not answered as failed");
    // The second failure doubles the wait: the same moment after it is still too soon.
    if (!pump_for(f, std::chrono::milliseconds(500)))
        return false;
    if (dispatch(f, extension_d, ELARIS_EXTENSION_EVENT_INSTALL) != 0)
        return fail("the backoff did not grow with the second failure");
    // Negative control: a worker with a script is not held back, and a start replaces the failed one.
    serve_script_of_a(f, extension_d);
    auto reports = f.provider.reports("classic=7");
    if (!f.start(extension_d, 2, "sw.js", false))
        return false;
    // Running, and the script ran: it asked for its import and reported what the import gave it.
    if (!f.running(extension_d) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("classic=7") > reports; }))
        return fail("a good script did not start after a failed one");
    return true;
}

bool events_sent_before_the_worker_is_up_wait_and_arrive_in_order(Fixture& f) {
    if (!f.start(extension_a, 15, "sw.js", false) || !f.running(extension_a))
        return fail("the worker did not start");
    elaris_ladybird_extension_worker_stop(f.bridge, extension_a);
    auto starts = info_of(f.bridge, extension_a).starts;
    auto installs = f.provider.reports("event=install");
    auto activates = f.provider.reports("event=activate");
    // The process may still be on its way out: that is the point.
    auto first = dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_INSTALL);
    auto second = dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_ACTIVATE);
    auto third = dispatch(f, extension_a, ELARIS_EXTENSION_EVENT_INSTALL);
    if (!first || !second || !third)
        return fail("an event was refused for a worker that was only stopped");
    for (auto id : {first, second, third}) {
        if (!f.answered(id, ELARIS_EXTENSION_EVENT_DISPATCHED))
            return fail("a queued event was not delivered");
    }
    std::vector<uint64_t> order;
    for (auto const& answer : f.events.answers) {
        if (answer.event_id == first || answer.event_id == second || answer.event_id == third)
            order.push_back(answer.event_id);
    }
    if (order != std::vector<uint64_t>{first, second, third})
        return fail("queued events were not answered in the order they were sent");
    if (info_of(f.bridge, extension_a).starts != starts + 1)
        return fail("queued events started the worker more than once");
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] {
            return f.provider.reports("event=install") == installs + 2 &&
                   f.provider.reports("event=activate") == activates + 1;
        }))
        return fail("the worker did not see the queued events");
    return true;
}

bool disabling_while_the_worker_is_starting_stops_it_before_it_runs(Fixture& f) {
    serve_script_of_a(f, extension_f);
    auto runs = running_events(f, extension_f);
    if (!f.start(extension_f, 1, "sw.js", false))
        return false;
    auto pid = info_of(f.bridge, extension_f).pid;
    auto event = dispatch(f, extension_f, ELARIS_EXTENSION_EVENT_INSTALL);
    if (event == 0 || info_of(f.bridge, extension_f).state != ELARIS_EXTENSION_WORKER_STARTING)
        return fail("the worker was not starting");
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_f, 2), "revoke"))
        return false;
    if (!f.answered(event, ELARIS_EXTENSION_EVENT_FAILED))
        return fail("an event for a worker that was disabled while starting was not answered as failed");
    if (!process_is_gone(f.bridge, pid))
        return fail("the worker that was disabled while starting is still running");
    if (!pump_for(f, std::chrono::milliseconds(500)))
        return false;
    if (running_events(f, extension_f) != runs)
        return fail("a worker that was disabled while starting reached Running");
    if (dispatch(f, extension_f, ELARIS_EXTENSION_EVENT_INSTALL) != 0)
        return fail("an event reached an extension that was disabled");
    // Negative control: at the floor it starts as any other.
    return (f.start(extension_f, 2, "sw.js", false) && f.running(extension_f)) ||
           fail("the extension did not start again at the floor: state " +
                std::to_string(info_of(f.bridge, extension_f).state) + ", pid " +
                std::to_string(info_of(f.bridge, extension_f).pid));
}

bool disabling_while_an_event_is_running_ends_it_at_once(Fixture& f) {
    f.provider.files[url_of(extension_e, "spin.js")] = {"text/javascript", "self.oninstall = () => { for (;;) {} };\n",
                                                        ""};
    if (!f.start(extension_e, 1, "spin.js", false) || !f.running(extension_e))
        return fail("the spinning worker did not start");
    auto pid = info_of(f.bridge, extension_e).pid;
    uint64_t hold = 0;
    if (!check(elaris_ladybird_extension_worker_hold(f.bridge, extension_e, &hold), "hold"))
        return false;
    auto event = dispatch(f, extension_e, ELARIS_EXTENSION_EVENT_INSTALL);
    if (event == 0)
        return fail("the event was refused");
    if (!pump_for(f, std::chrono::milliseconds(300)))
        return false;
    if (info_of(f.bridge, extension_e).pid != pid || !answers_for(f, event).empty())
        return fail("the worker was not stuck in the event");
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_e, 2), "revoke"))
        return false;
    if (!process_is_gone(f.bridge, pid))
        return fail("a worker stuck in an event survived its extension being disabled");
    // Answered as failed by the browser, not as timed out and not as dispatched.
    if (answers_for(f, event) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_FAILED})
        return fail("the event of a disabled worker was not answered once, as failed");
    // The hold was the worker's, and goes with it.
    elaris_ladybird_extension_worker_release(f.bridge, extension_e, hold);
    return true;
}

bool an_answer_from_a_replaced_generation_is_ignored(Fixture& f) {
    // The old worker answers its event late, after it was replaced: 700 ms of work in the handler.
    f.provider.files[url_of(extension_g, "slow.js")] = {"text/javascript",
                                                        "self.oninstall = () => { fetch('/report?slow=began'); const "
                                                        "end = Date.now() + 700; while (Date.now() < end) {} };\n",
                                                        ""};
    f.provider.files[url_of(extension_g, "quick.js")] = {"text/javascript", "self.oninstall = () => {};\n", ""};
    auto limits = default_limits();
    limits.close_grace_ms = 4000; // The old process is let finish its handler before it is killed.
    if (!set_limits(f.bridge, limits) || !f.start(extension_g, 1, "slow.js", false) || !f.running(extension_g))
        return fail("the slow worker did not start");
    auto stale = dispatch(f, extension_g, ELARIS_EXTENSION_EVENT_INSTALL);
    auto old_agent = elaris_ladybird_test_extension_worker_agent(f.bridge, extension_g);
    if (stale == 0)
        return fail("the slow event was refused");
    // The handler is well into its work when the worker is replaced.
    if (!pump_for(f, std::chrono::milliseconds(200)))
        return false;
    if (!answers_for(f, stale).empty())
        return fail("the slow worker answered before it was replaced");
    if (!f.start(extension_g, 2, "quick.js", false))
        return false;
    if (!f.answered(stale, ELARIS_EXTENSION_EVENT_FAILED))
        return fail("the event of the replaced worker was not answered as failed: " + std::to_string(stale) + " got " +
                    std::to_string(answers_for(f, stale).size()) + " answers, first " +
                    (answers_for(f, stale).empty() ? std::string("-") : std::to_string(answers_for(f, stale)[0])));
    if (!f.running(extension_g))
        return fail("the replacement did not come up");
    auto fresh = dispatch(f, extension_g, ELARIS_EXTENSION_EVENT_INSTALL);
    if (fresh == 0 || !f.answered(fresh, ELARIS_EXTENSION_EVENT_DISPATCHED))
        return fail("the replacement did not take an event");
    // Long enough for the old handler to have finished and said so, if it could.
    if (!pump_for(f, std::chrono::milliseconds(2000)))
        return false;
    if (answers_for(f, stale) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_FAILED})
        return fail("a replaced worker's late answer was taken");
    // The old worker speaks, as its process would over IPC: by its own ID, for its own event, claiming success.
    auto submit = [&](uint64_t agent, uint64_t event) {
        return check(elaris_ladybird_test_submit_extension_event_answer(f.bridge, agent, event, 1), "submit answer");
    };
    auto fresh_agent = elaris_ladybird_test_extension_worker_agent(f.bridge, extension_g);
    if (old_agent == 0 || fresh_agent == 0 || old_agent == fresh_agent)
        return fail("the replacement has no agent of its own");
    // The old worker's ID, the new worker's ID with the old event, and an event nobody sent.
    if (!submit(old_agent, stale) || !submit(fresh_agent, stale) || !submit(fresh_agent, stale + 1000) ||
        !submit(old_agent, fresh))
        return false;
    if (!pump_for(f, std::chrono::milliseconds(200)))
        return false;
    if (answers_for(f, stale) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_FAILED})
        return fail("an answer submitted by the replaced worker was taken");
    if (answers_for(f, fresh) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_DISPATCHED})
        return fail("an answer submitted by the replaced worker settled the new worker's event");
    if (answers_for(f, fresh) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_DISPATCHED})
        return fail("the new worker's event was answered other than once, as dispatched");
    return set_limits(f.bridge, default_limits());
}

bool a_negative_control_for_answers_a_live_worker_event_is_settled_once(Fixture& f) {
    // The same hook, aimed at the worker that does hold the event, is taken, and only once: the hook is what speaks.
    f.provider.files[url_of(extension_e, "spin.js")] = {"text/javascript", "self.oninstall = () => { for (;;) {} };\n",
                                                        ""};
    if (!f.start(extension_e, 5, "spin.js", false) || !f.running(extension_e))
        return fail("the stuck worker did not start");
    auto event = dispatch(f, extension_e, ELARIS_EXTENSION_EVENT_INSTALL);
    auto agent = elaris_ladybird_test_extension_worker_agent(f.bridge, extension_e);
    if (event == 0 || agent == 0 || !answers_for(f, event).empty())
        return fail("the stuck worker took its event");
    auto submit = [&] {
        return check(elaris_ladybird_test_submit_extension_event_answer(f.bridge, agent, event, 1), "submit answer");
    };
    if (!submit() || !submit() || !pump_for(f, std::chrono::milliseconds(100)))
        return false;
    if (answers_for(f, event) != std::vector<int32_t>{ELARIS_EXTENSION_EVENT_DISPATCHED})
        return fail("the worker's own answer was not taken exactly once");
    return check(elaris_ladybird_extension_worker_stop(f.bridge, extension_e), "stop");
}

bool a_hold_belongs_to_the_worker_that_took_it(Fixture& f) {
    // An event limit short enough to show a hold that outlived its worker, and an idle limit that does not interfere.
    auto limits = default_limits();
    limits.event_ms = 600;
    limits.idle_ms = 30000;
    if (!set_limits(f.bridge, limits) || !f.start(extension_a, 30, "sw.js", false) || !f.running(extension_a))
        return fail("the first worker did not start");
    uint64_t old_hold = 0;
    if (!check(elaris_ladybird_extension_worker_hold(f.bridge, extension_a, &old_hold), "hold"))
        return false;
    // Replaced while held: the hold goes with the worker, and neither its limit nor its release touches the next.
    if (!f.start(extension_a, 31, "sw.js", false) || !f.running(extension_a))
        return fail("the replacement did not start");
    auto pid = info_of(f.bridge, extension_a).pid;
    if (!pump_for(f, std::chrono::milliseconds(1200)))
        return false;
    if (info_of(f.bridge, extension_a).state != ELARIS_EXTENSION_WORKER_RUNNING ||
        info_of(f.bridge, extension_a).pid != pid)
        return fail("a hold of the replaced worker ended its replacement");
    uint64_t hold = 0;
    if (!check(elaris_ladybird_extension_worker_hold(f.bridge, extension_a, &hold), "hold") || hold == old_hold)
        return fail("the new worker's hold shares an ID with the old one's");
    // Releasing the old worker's ID must not release the new worker's hold: it still times out as held.
    if (!check(elaris_ladybird_extension_worker_release(f.bridge, extension_a, old_hold), "release"))
        return false;
    limits.idle_ms = 100;
    limits.event_ms = 30000;
    if (!set_limits(f.bridge, limits))
        return false;
    if (!pump_for(f, std::chrono::milliseconds(600)))
        return false;
    if (info_of(f.bridge, extension_a).state != ELARIS_EXTENSION_WORKER_RUNNING)
        return fail("releasing another worker's hold released this one's");
    // Revoked while held: the process is gone with its hold, and nothing can be held until the extension is registered.
    pid = info_of(f.bridge, extension_a).pid;
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_a, 40), "revoke"))
        return false;
    if (!process_is_gone(f.bridge, pid))
        return fail("a held worker survived revocation");
    uint64_t after = 0;
    if (elaris_ladybird_extension_worker_hold(f.bridge, extension_a, &after) == 0)
        return fail("a hold was taken on a revoked extension");
    if (!check(elaris_ladybird_extension_worker_release(f.bridge, extension_a, hold), "release") ||
        elaris_ladybird_extension_worker_info(f.bridge, extension_a, nullptr) == 0)
        return fail("releasing a hold of a revoked worker did something");
    return set_limits(f.bridge, default_limits());
}

bool limits_that_a_timer_cannot_take_are_refused(Fixture& f) {
    auto limits = default_limits();
    limits.idle_ms = std::numeric_limits<uint64_t>::max();
    if (elaris_ladybird_set_extension_worker_limits(f.bridge, &limits) == 0)
        return fail("a limit that is negative as a duration was accepted");
    limits = default_limits();
    limits.event_ms = 0;
    if (elaris_ladybird_set_extension_worker_limits(f.bridge, &limits) == 0)
        return fail("a limit of zero was accepted");
    // Control: the defaults are.
    return set_limits(f.bridge, default_limits());
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    if (argc != 3) {
        std::cerr << "usage: elaris_ladybird_extension_workers RESOURCE_DIR PROFILE_DIR\n";
        return 2;
    }
    auto profile = std::filesystem::absolute(argv[2]);
    std::filesystem::create_directories(profile);

    Provider provider;
    auto add = [&](char const* extension, char const* path, std::string body, char const* type,
                   std::string private_to = "") {
        provider.files[url_of(extension, path)] = {type, move(body), move(private_to)};
    };
    add(extension_a, "sw.js",
        "importScripts('lib.js');\n"
        "fetch('/report?classic=' + self.libValue + '&scope=' + self.constructor.name + '&origin=' +\n"
        "      self.location.protocol + '&secure=' + self.isSecureContext);\n"
        "self.oninstall = () => fetch('/report?event=install');\n"
        "self.onactivate = () => fetch('/report?event=activate');\n"
        "fetch('chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/secret.txt')\n"
        "    .then((r) => fetch('/report?peek=' + (r.ok ? 'read' : 'blocked')), () => "
        "fetch('/report?peek=blocked'));\n",
        "text/javascript");
    add(extension_a, "lib.js", "self.libValue = 7;\n", "text/javascript");
    add(extension_b, "module.js", "import { value } from './dep.js';\nfetch('/report?module=' + value);\n",
        "text/javascript");
    add(extension_b, "dep.js", "export const value = 'dep';\n", "text/javascript");
    add(extension_b, "secret.txt", "private to b", "text/plain", extension_b);

    Events events;
    ElarisLadybird* bridge = nullptr;
    if (!check(elaris_ladybird_create(argv[1], profile.c_str(), on_event, &events, &bridge), "initialize") ||
        !check(elaris_ladybird_set_extension_resource_provider(bridge, provide, &provider), "set provider"))
        return 1;

    Fixture fixture{bridge, provider, events};
    bool passed =
        a_classic_worker_runs_under_the_extension_origin(fixture) &&
        a_module_worker_loads_its_imports_from_the_package(fixture) &&
        two_extensions_have_separate_processes_and_cannot_reach_each_other(fixture) &&
        a_worker_that_goes_idle_stops_and_leaves_no_process(fixture) &&
        events_reach_the_worker_and_wake_it_when_it_is_stopped(fixture) &&
        malformed_and_unregistered_events_are_refused(fixture) &&
        revoking_kills_the_worker_and_refuses_a_restart(fixture) && a_remote_script_cannot_be_imported(fixture) &&
        replacing_a_running_worker_leaves_one_process_and_needs_no_delay(fixture) &&
        an_event_that_is_never_answered_ends_the_worker(fixture) &&
        a_hold_keeps_a_worker_alive_while_the_browser_works_for_it(fixture) &&
        a_worker_killed_from_outside_is_noticed_and_comes_back_after_its_backoff(fixture) &&
        a_worker_that_cannot_start_is_not_started_in_a_loop(fixture) &&
        events_sent_before_the_worker_is_up_wait_and_arrive_in_order(fixture) &&
        disabling_while_the_worker_is_starting_stops_it_before_it_runs(fixture) &&
        disabling_while_an_event_is_running_ends_it_at_once(fixture) &&
        an_answer_from_a_replaced_generation_is_ignored(fixture) &&
        a_negative_control_for_answers_a_live_worker_event_is_settled_once(fixture) &&
        a_hold_belongs_to_the_worker_that_took_it(fixture) && limits_that_a_timer_cannot_take_are_refused(fixture);

    // Shutdown with a worker running, one stuck in an event and one still starting: none of them outlives the browser.
    std::vector<int> pids;
    if (passed) {
        passed = fixture.start(extension_a, 50, "sw.js", false) && fixture.running(extension_a) &&
                 fixture.start(extension_e, 3, "spin.js", false) && fixture.running(extension_e) &&
                 dispatch(fixture, extension_e, ELARIS_EXTENSION_EVENT_INSTALL) != 0 &&
                 fixture.start(extension_c, 2, "spin.js", false);
        for (auto const* extension : {extension_a, extension_e, extension_c})
            pids.push_back(info_of(bridge, extension).pid);
        if (passed && info_of(bridge, extension_c).state != ELARIS_EXTENSION_WORKER_STARTING)
            passed = fail("no worker was starting at shutdown");
    }
    elaris_ladybird_destroy(bridge);
    // The browser is the parent of its helpers and is gone, so a helper that has ended is for the test to reap.
    for (auto pid : pids) {
        bool gone = false;
        for (int waited = 0; waited < 500 && !gone; ++waited) {
            int status = 0;
            gone = pid <= 0 || waitpid(pid, &status, WNOHANG) == pid || (kill(pid, 0) != 0 && errno == ESRCH);
            if (!gone)
                std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
        if (!gone) {
            passed = fail("a worker process outlived the browser");
            kill(pid, SIGKILL);
        }
    }
    std::cout << (passed ? "extension workers: all checks passed\n" : "extension workers: FAILED\n");
    return passed ? 0 : 1;
}
