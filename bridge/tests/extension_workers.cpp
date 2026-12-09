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
#include <map>
#include <string>
#include <thread>
#include <unistd.h>
#include <vector>

#include "dev_options.h"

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
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, 300, 60000), "set limits"))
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
    check(elaris_ladybird_set_extension_worker_limits(f.bridge, 30000, 300000), "restore limits");
    return true;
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
    return true;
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
    bool passed = a_classic_worker_runs_under_the_extension_origin(fixture) &&
                  a_module_worker_loads_its_imports_from_the_package(fixture) &&
                  two_extensions_have_separate_processes_and_cannot_reach_each_other(fixture) &&
                  a_worker_that_goes_idle_stops_and_leaves_no_process(fixture) &&
                  events_reach_the_worker_and_wake_it_when_it_is_stopped(fixture) &&
                  malformed_and_unregistered_events_are_refused(fixture) &&
                  revoking_kills_the_worker_and_refuses_a_restart(fixture) &&
                  a_remote_script_cannot_be_imported(fixture);

    elaris_ladybird_destroy(bridge);
    std::cout << (passed ? "extension workers: all checks passed\n" : "extension workers: FAILED\n");
    return passed ? 0 : 1;
}
