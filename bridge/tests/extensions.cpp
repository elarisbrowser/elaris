// Runs the extension world against a real Ladybird view: scripts run in an isolated world of the page's own renderer,
// the page and the script cannot see each other's JavaScript, DOM changes are shared, requests for a document that has
// moved on or from before a revocation are ignored, and revoking stops what a script left running.
//
// The page is served on loopback and the page title is the observation channel: the page and the scripts report by
// setting document.title, which the view raises as a TITLE event.

#include <elaris_ladybird.h>

#include <arpa/inet.h>
#include <array>
#include <atomic>
#include <chrono>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <map>
#include <netinet/in.h>
#include <string>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

#include "dev_options.h"

namespace {

constexpr char const* extension_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
constexpr char const* extension_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
constexpr char const* extension_c = "cccccccccccccccccccccccccccccccc";
constexpr uint64_t main_view_id = 1;

// The page polls for the isolated script's mark. It reports what it can see of the script's globals, and what the
// script reported seeing of its.
constexpr char const* isolation_page = R"(<!doctype html><title>start</title><body><p id="target">page</p><script>
window.pageGlobal = "page";
const baseline = new Set(Object.getOwnPropertyNames(window));
// The extension's wrappers must live in its own world: the page's own functions stay the engine's.
const isNative = [EventTarget.prototype.addEventListener, window.setTimeout, window.setInterval, window.queueMicrotask]
    .every((fn) => Function.prototype.toString.call(fn).includes("[native code]"));
// What the page can reach of the extension and of any extension API: nothing but the shared DOM.
function reach() {
    const leaked = Object.getOwnPropertyNames(window).filter((name) => !baseline.has(name) && name !== "pageGlobal");
    const apis = [typeof chrome, typeof browser, typeof ladybird, typeof internals, typeof window.extSecret].join(",");
    const prototypes = [typeof document.body.extHook, typeof [].extPoison].join(",");
    return "leaked=" + leaked.length + " apis=" + apis + " protos=" + prototypes;
}
setInterval(() => {
    const seen = document.documentElement.dataset.extSaw;
    if (seen !== undefined)
        document.title = "saw ext=" + typeof window.extSecret + " extsaw=" + seen + " text=" + document.getElementById("target").textContent + " native=" + isNative + " " + reach();
}, 25);
</script>)";

// Nothing on this page touches the title, so every change comes from the extension.
constexpr char const* quiet_page = "<!doctype html><title>quiet</title><body>quiet";

struct Server {
    int listener = -1;
    uint16_t port = 0;
    std::atomic<bool> stop{false};
    std::thread thread;

    bool start() {
        listener = socket(AF_INET, SOCK_STREAM, 0);
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        socklen_t length = sizeof address;
        if (listener < 0 || bind(listener, reinterpret_cast<sockaddr*>(&address), sizeof address) != 0 ||
            listen(listener, 16) != 0 || getsockname(listener, reinterpret_cast<sockaddr*>(&address), &length) != 0)
            return false;
        port = ntohs(address.sin_port);
        thread = std::thread([this] { serve(); });
        return true;
    }

    void serve() {
        while (!stop) {
            int client = accept(listener, nullptr, nullptr);
            if (client < 0)
                break;
            char request[2048] = {};
            auto received = recv(client, request, sizeof request - 1, 0);
            std::string_view head(request, received > 0 ? static_cast<size_t>(received) : 0);
            auto body = std::string(head.starts_with("GET /quiet") ? quiet_page : isolation_page);
            auto response =
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: " +
                std::to_string(body.size()) + "\r\nConnection: close\r\n\r\n" + body;
            send(client, response.data(), response.size(), 0);
            close(client);
        }
    }

    ~Server() {
        stop = true;
        if (listener >= 0) {
            shutdown(listener, SHUT_RDWR);
            close(listener);
        }
        if (thread.joinable())
            thread.join();
    }

    std::string url(char const* path = "/", char const* host = "127.0.0.1") const {
        return "http://" + std::string(host) + ":" + std::to_string(port) + path;
    }
};

struct Events {
    std::string title;
    unsigned titles = 0;
    unsigned loads_finished = 0;
    // The same, per view, for the test that runs several.
    std::map<uint64_t, std::vector<std::string>> history;
    std::map<uint64_t, unsigned> loads;
};

void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    if (event->kind == ELARIS_LADYBIRD_TITLE) {
        events.title = event->text ? event->text : "";
        ++events.titles;
        events.history[event->view_id].push_back(events.title);
    }
    if (event->kind == ELARIS_LADYBIRD_LOADING && !event->value) {
        ++events.loads_finished;
        ++events.loads[event->view_id];
    }
}

bool check(int32_t result, char const* operation) {
    if (result == 0)
        return true;
    std::cerr << operation << " failed: " << elaris_ladybird_last_error() << '\n';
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

void settle(ElarisLadybird* bridge, std::chrono::milliseconds duration) {
    wait_until(bridge, duration, [] { return false; });
}

std::string escape(std::string_view text) {
    std::string out;
    for (char c : text) {
        if (c == '"' || c == '\\')
            out += '\\';
        out += c == '\n' ? ' ' : c;
    }
    return out;
}

// The engine's ID of a document. A navigation to the same URL makes a new document with a new ID.
struct Document {
    uint64_t namespace_id = 0;
    uint64_t local_id = 0;
};

std::string document_json(Document document) {
    return R"({"namespace":)" + std::to_string(document.namespace_id) + R"(,"local":)" +
           std::to_string(document.local_id) + "}";
}

std::string run_request(char const* extension, uint64_t generation, Document document, std::string_view script) {
    return std::string(R"({"op":"run","extension":")") + extension + R"(","generation":)" + std::to_string(generation) +
           R"(,"document":)" + document_json(document) + R"(,"scripts":[{"name":"test.js","source":")" +
           escape(script) + R"("}]})";
}

bool current_document(ElarisLadybirdView* view, Document& document) {
    return check(elaris_ladybird_view_document_id(view, &document.namespace_id, &document.local_id), "document ID");
}

struct Page {
    ElarisLadybird* bridge;
    ElarisLadybirdView* view;
    Events& events;

    bool load(std::string const& url) {
        auto before = events.loads_finished;
        return check(elaris_ladybird_load(view, url.c_str()), "load") &&
               wait_until(bridge, std::chrono::seconds(30), [&] { return events.loads_finished > before; });
    }
    Document document() const {
        Document document;
        current_document(view, document);
        return document;
    }
    // Runs in the document the view shows now.
    bool run(char const* extension, uint64_t generation, std::string_view script) {
        return run_in(document(), extension, generation, script);
    }
    // Runs in a document the host planned for earlier, which may have been replaced since.
    bool run_in(Document planned_for, char const* extension, uint64_t generation, std::string_view script) {
        return check(
            elaris_ladybird_extension_run(view, run_request(extension, generation, planned_for, script).c_str()),
            "extension run");
    }
    bool title_becomes(std::string const& expected, int seconds = 10) {
        return wait_until(bridge, std::chrono::seconds(seconds), [&] { return events.title == expected; });
    }
};

bool fail(char const* what) {
    std::cerr << "FAIL: " << what << '\n';
    return false;
}

bool isolated_script_changes_the_dom_and_stays_private(Page& page, Server const& server) {
    auto url = server.url();
    if (!page.load(url))
        return fail("the page did not load");
    // The script sets its own global, looks for the page's, and changes the DOM the page also sees.
    auto script = "window.extSecret = 'secret';"
                  "document.getElementById('target').textContent = 'changed';"
                  "document.documentElement.dataset.extSaw = typeof pageGlobal;"
                  "Element.prototype.extHook = () => 1; Array.prototype.extPoison = 1;";
    if (!page.run(extension_a, 1, script))
        return false;
    if (!page.title_becomes("saw ext=undefined extsaw=undefined text=changed native=true leaked=0 "
                            "apis=undefined,undefined,undefined,undefined,undefined protos=undefined,undefined")) {
        std::cerr << "last title: '" << page.events.title << "'\n";
        return fail("the isolated script did not run, or the page and the script can see each other's globals");
    }
    return true;
}

bool a_once_listener_can_be_added_again(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    // Listeners are wrapped so revoking can take them back; the wrapping must not change how they behave.
    auto script = "let count = 0; const listener = () => { document.title = 'once ' + (++count); };"
                  "document.addEventListener('probe', listener, { once: true });"
                  "document.dispatchEvent(new Event('probe'));"
                  "document.addEventListener('probe', listener, { once: true });"
                  "document.dispatchEvent(new Event('probe'));"
                  "document.dispatchEvent(new Event('probe'));";
    if (!page.run(extension_a, 1, script))
        return false;
    return page.title_becomes("once 2") || fail("a once listener did not run again after being added again");
}

bool a_document_that_moved_on_is_left_alone(Page& page, Server const& server) {
    if (!page.load(server.url("/")))
        return fail("the page did not load");
    auto planned_for = page.document();
    if (!page.load(server.url("/quiet")))
        return fail("the second page did not load");
    // Planned for the document that was replaced: the renderer must not run it here.
    if (!page.run_in(planned_for, extension_a, 1, "document.title = 'wrong document ran'"))
        return false;
    settle(page.bridge, std::chrono::milliseconds(1500));
    if (page.events.title == "wrong document ran")
        return fail("a script ran in a document other than the one it was planned for");
    // The same script for the current document does run, so the silence above was the check and not a dead channel.
    if (!page.run(extension_a, 1, "document.title = 'right document ran'"))
        return false;
    return page.title_becomes("right document ran") || fail("a script for the current document did not run");
}

// A URL does not name a document: after a navigation to the same address, a request planned for the earlier document
// must still be refused.
bool a_request_for_a_document_replaced_at_the_same_url_is_refused(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    auto planned_for = page.document();
    if (!page.load(url))
        return fail("the page did not load again");
    auto current = page.document();
    if (planned_for.namespace_id == current.namespace_id && planned_for.local_id == current.local_id)
        return fail("a navigation to the same URL kept the document ID");
    if (!page.run_in(planned_for, extension_a, 1, "document.title = 'stale document ran'"))
        return false;
    settle(page.bridge, std::chrono::milliseconds(1500));
    if (page.events.title == "stale document ran")
        return fail("a request for a replaced document ran in its replacement at the same URL");
    if (!page.run(extension_a, 1, "document.title = 'replacement ran'"))
        return false;
    return page.title_becomes("replacement ran") || fail("a request for the current document did not run");
}

bool revoking_stops_a_script_that_is_still_running(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    // Registers an interval, a listener and a timer, as a content script that stays active would.
    auto script = "let n = 0;"
                  "setInterval(() => { document.title = 'tick ' + (++n); }, 20);"
                  "document.addEventListener('click', () => { document.title = 'clicked'; });"
                  "setTimeout(() => { document.title = 'late'; }, 600);";
    if (!page.run(extension_b, 2, script))
        return false;
    if (!wait_until(page.bridge, std::chrono::seconds(10), [&] { return page.events.title.starts_with("tick "); }))
        return fail("the script never ticked");

    if (!check(elaris_ladybird_extension_revoke(page.bridge, extension_b, 3), "revoke"))
        return false;
    settle(page.bridge, std::chrono::milliseconds(300));
    auto after_revoke = page.events.titles;
    auto title_after_revoke = page.events.title;
    settle(page.bridge, std::chrono::milliseconds(1500));
    if (page.events.titles != after_revoke || page.events.title != title_after_revoke) {
        std::cerr << "title kept changing: '" << title_after_revoke << "' -> '" << page.events.title << "'\n";
        return fail("a revoked script kept running");
    }
    return true;
}

bool a_request_from_before_the_revocation_is_ignored(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    // Extension B was revoked at generation 3: generation 2 is the extension as it was before.
    if (!page.run(extension_b, 2, "document.title = 'stale generation ran'"))
        return false;
    settle(page.bridge, std::chrono::milliseconds(1500));
    if (page.events.title == "stale generation ran")
        return fail("a request from before the revocation ran");
    // Enabled again, with a newer generation, it runs.
    if (!page.run(extension_b, 4, "document.title = 'new generation ran'"))
        return false;
    return page.title_becomes("new generation ran") || fail("a request with a newer generation did not run");
}

bool a_half_valid_request_runs_nothing(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    auto request = std::string(R"({"op":"run","extension":")") + extension_a + R"(","generation":1,"document":)" +
                   document_json(page.document()) +
                   R"(,"scripts":[{"name":"a.js","source":"document.title = 'first ran'"},{"name":"b.js"}]})";
    // The browser refuses a request that is not well formed as a whole, so nothing is sent.
    if (elaris_ladybird_extension_run(page.view, request.c_str()) == 0)
        return fail("a request with a malformed script was accepted");
    settle(page.bridge, std::chrono::milliseconds(1500));
    return page.events.title != "first ran" || fail("a script ran from a request that was not valid as a whole");
}

// The engine, not the extension's own code, stops revoked work. These are ways of scheduling work that nothing
// in the extension world wraps or tracks, so the engine's refusal to enter a revoked realm is the only thing stopping
// them. Each ticks before the revocation, as its own control, and none does after.
bool revoking_stops_work_the_extension_world_does_not_track(Page& page, Server const& server) {
    auto url = server.url("/quiet");
    if (!page.load(url))
        return fail("the page did not load");
    auto script = R"JS(
      try {
        const tick = (name) => { document.title = name + ' ' + (globalThis[name] = (globalThis[name] || 0) + 1); };
        /* Animation frames. */
        const frame = () => { tick('frame'); requestAnimationFrame(frame); };
        requestAnimationFrame(frame);
        /* A message port's handler property, which is not an event listener the world registered. */
        const channel = new MessageChannel();
        channel.port1.onmessage = () => { tick('port'); channel.port2.postMessage(0); };
        channel.port2.postMessage(0);
        /* An async function continuing after each task, and a promise chain. */
        const nextTask = () => new Promise((resolve) => {
            const next = new MessageChannel();
            next.port1.onmessage = resolve;
            next.port2.postMessage(0);
        });
        (async () => { for (;;) { await nextTask(); tick('async'); } })();
        const chain = () => nextTask().then(() => { tick('then'); chain(); });
        chain();
        /* A string timer is compiled when it fires, long after the world could have been asked. */
        setTimeout("document.title = 'string ran'", 700);
        /* An observer other than MutationObserver. */
        new ResizeObserver(() => tick('resize')).observe(document.documentElement);
      } catch (error) { document.title = 'error ' + error.name + ': ' + error.message; }
    )JS";
    if (!page.run(extension_c, 2, script))
        return false;
    auto seen = [&](char const* prefix) {
        for (auto const& title : page.events.history[main_view_id])
            if (title.starts_with(prefix))
                return true;
        return false;
    };
    if (!wait_until(page.bridge, std::chrono::seconds(10),
                    [&] { return seen("frame ") && seen("port ") && seen("async ") && seen("then "); })) {
        for (auto const& title : page.events.history[main_view_id])
            std::cerr << "  title: " << title << '\n';
        return fail("the control paths never ticked, so silence afterwards would prove nothing");
    }

    if (!check(elaris_ladybird_extension_revoke(page.bridge, extension_c, 3), "revoke"))
        return false;
    settle(page.bridge, std::chrono::milliseconds(300));
    auto count = page.events.history[main_view_id].size();
    settle(page.bridge, std::chrono::milliseconds(1500));
    auto const& history = page.events.history[main_view_id];
    if (history.size() != count) {
        std::cerr << "title kept changing: '" << history[count] << "'\n";
        return fail("revoked work kept running through a way of scheduling it that the world does not track");
    }
    return true;
}

// A string callback is compiled when its timer fires, in the page's realm rather than the world's, so it would run
// the extension's code in the page's world. The engine refuses it where the timer is set.
bool a_string_timer_is_refused(Page& page, Server const& server) {
    if (!page.load(server.url("/quiet")))
        return fail("the page did not load");
    auto script = "try { setTimeout(\"document.title = 'string ran'\", 0); document.title = 'accepted'; }"
                  "catch (error) { document.title = 'refused ' + error.name; }";
    if (!page.run(extension_a, 1, script))
        return false;
    return page.title_becomes("refused TypeError") || fail("a string timer was accepted in an extension world");
}

// Several views are several WebContent processes. One revocation has to stop the extension in all of them,
// and must leave another extension running in the same pages, or silence would prove nothing.
bool revoking_reaches_every_web_content_process(ElarisLadybird* bridge, Events& events, Server const& server) {
    constexpr uint64_t first_view = 10;
    constexpr size_t view_count = 3;
    std::vector<ElarisLadybirdView*> views;
    auto destroy_views = [&] {
        for (auto* view : views)
            elaris_ladybird_destroy_view(view);
    };

    // Ladybird shares one renderer between tabs of a site, so two sites make two processes and the third view
    // shares the first one's.
    std::array<std::string, view_count> urls = {server.url("/quiet"), server.url("/quiet", "localhost"),
                                                server.url("/quiet")};
    for (size_t index = 0; index < view_count; ++index) {
        auto id = first_view + index;
        auto const& url = urls[index];
        ElarisLadybirdView* view = nullptr;
        if (!check(elaris_ladybird_create_view(bridge, id, &view), "create view"))
            return destroy_views(), false;
        views.push_back(view);
        auto before = events.loads[id];
        if (!check(elaris_ladybird_resize(view, 400, 300, 1), "resize") ||
            !check(elaris_ladybird_load(view, url.c_str()), "load") ||
            !wait_until(bridge, std::chrono::seconds(30), [&] { return events.loads[id] > before; }))
            return destroy_views(), fail("a view did not load");
    }

    // The views must really be served by different processes, or this tests nothing new.
    char* json = nullptr;
    if (!check(elaris_ladybird_processes(bridge, &json), "processes"))
        return destroy_views(), false;
    std::string processes = json;
    elaris_ladybird_free_string(json);
    std::vector<std::string> pids;
    for (size_t index = 0; index < view_count; ++index) {
        auto marker = processes.find("\"view\":" + std::to_string(first_view + index));
        auto pid = marker == std::string::npos ? std::string::npos : processes.rfind("\"pid\":", marker);
        if (pid == std::string::npos) {
            std::cerr << processes << '\n';
            return destroy_views(), fail("a view is not listed in a process");
        }
        pids.push_back(processes.substr(pid, processes.find(',', pid) - pid));
    }
    if (pids[0] == pids[1] || pids[0] != pids[2])
        return std::cerr << processes << '\n', destroy_views(), fail("the views are not spread over two processes");

    // Extension A ticks as a control; extension B is the one that gets revoked.
    for (size_t index = 0; index < view_count; ++index) {
        auto id = first_view + index;
        auto ticking = [&](char const* name, char const* extension, uint64_t generation) {
            auto script =
                std::string("let n = 0; setInterval(() => { document.title = '") + name + " ' + (++n); }, 20);";
            Document document;
            return current_document(views[index], document) &&
                   check(elaris_ladybird_extension_run(views[index],
                                                       run_request(extension, generation, document, script).c_str()),
                         "extension run");
        };
        if (!ticking("A", extension_a, 100) || !ticking("B", extension_b, 100))
            return destroy_views(), false;
        auto seen = [&](char const* prefix) {
            for (auto const& title : events.history[id])
                if (title.starts_with(prefix))
                    return true;
            return false;
        };
        if (!wait_until(bridge, std::chrono::seconds(10), [&] { return seen("A ") && seen("B "); }))
            return destroy_views(), fail("both extensions did not run in every view");
    }

    if (!check(elaris_ladybird_extension_revoke(bridge, extension_b, 101), "revoke"))
        return destroy_views(), false;
    settle(bridge, std::chrono::milliseconds(300));
    std::map<uint64_t, size_t> mark;
    for (size_t index = 0; index < view_count; ++index)
        mark[first_view + index] = events.history[first_view + index].size();
    settle(bridge, std::chrono::milliseconds(1500));

    bool passed = true;
    for (size_t index = 0; index < view_count; ++index) {
        auto id = first_view + index;
        auto const& history = events.history[id];
        if (history.size() <= mark[id]) {
            std::cerr << "view " << id << ": the control extension stopped too\n";
            passed = false;
        }
        for (size_t at = mark[id]; at < history.size(); ++at) {
            if (history[at].starts_with("B ")) {
                std::cerr << "view " << id << ": revoked extension still ran: " << history[at] << '\n';
                passed = false;
                break;
            }
        }
    }
    destroy_views();
    return passed || fail("revocation did not reach every process");
}

bool malformed_requests_are_refused(Page& page) {
    for (auto const* request : {"", "{", "[]", R"({"op":"revoke","extension":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"})",
                                R"({"op":"run","extension":"short"})", R"({"op":"run"})"}) {
        if (elaris_ladybird_extension_run(page.view, request) == 0)
            return fail("a malformed extension request was accepted");
    }
    if (elaris_ladybird_extension_revoke(page.bridge, "UPPERCASEUPPERCASEUPPERCASEUPPERCA", 1) == 0 ||
        elaris_ladybird_extension_revoke(page.bridge, "../../etc", 1) == 0)
        return fail("a revocation for an invalid extension was accepted");
    return true;
}

// A page served by the browser process and revoked before it commits. While `revoke_while_serving` is set, the
// provider revokes the extension as it answers, which is a disable landing between the answer and the commit. The same
// page, served without that, is the control: it commits and runs. No extension process exists when the racing load
// starts, because a revoke kills the one pinned to the extension, and that would fail the load for another reason.
struct Racing {
    ElarisLadybird* bridge;
    bool revoke_while_serving = false;
    unsigned served = 0;
};

int32_t serve_and_revoke(void* context, ElarisExtensionResourceRequest const*, ElarisExtensionResource* out) {
    static constexpr char const* body = "<!doctype html><title>RAN</title><body>page";
    auto& racing = *static_cast<Racing*>(context);
    ++racing.served;
    if (racing.revoke_while_serving && elaris_ladybird_extension_revoke(racing.bridge, extension_a, 50) != 0)
        return 1;
    out->headers_json = R"([["Content-Type","text/html"]])";
    out->body = reinterpret_cast<uint8_t const*>(body);
    out->body_len = strlen(body);
    return 0;
}

bool a_page_revoked_before_it_commits_does_not_run(Page& page) {
    Racing racing{page.bridge};
    if (!check(elaris_ladybird_set_extension_resource_provider(page.bridge, serve_and_revoke, &racing), "provider"))
        return false;
    auto url = std::string("chrome-extension://") + extension_a + "/race.html";
    page.events.history[main_view_id].clear();
    racing.revoke_while_serving = true;
    if (!check(elaris_ladybird_load(page.view, url.c_str()), "load"))
        return false;
    settle(page.bridge, std::chrono::seconds(3));
    if (racing.served == 0)
        return fail("the racing page was never served, so the test checked nothing");
    for (auto const& title : page.events.history[main_view_id]) {
        if (title == "RAN")
            return fail("a page revoked before it committed ran");
    }
    // The control: the same page, with nothing revoked while it is served, commits and runs.
    racing.revoke_while_serving = false;
    page.events.title.clear();
    if (!check(elaris_ladybird_load(page.view, url.c_str()), "load") || !page.title_becomes("RAN"))
        return fail("the page did not run when nothing was revoked while it was served");
    return check(elaris_ladybird_set_extension_resource_provider(page.bridge, nullptr, nullptr), "clear provider");
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    if (argc != 3) {
        std::cerr << "usage: elaris_ladybird_extensions RESOURCE_DIR PROFILE_DIR\n";
        return 2;
    }

    Server server;
    if (!server.start()) {
        std::cerr << "could not start the loopback server\n";
        return 1;
    }

    auto profile = std::filesystem::absolute(argv[2]);
    std::filesystem::create_directories(profile);
    Events events;
    ElarisLadybird* bridge = nullptr;
    if (!check(elaris_ladybird_create(argv[1], profile.c_str(), on_event, &events, &bridge), "initialize"))
        return 1;
    ElarisLadybirdView* view = nullptr;
    if (!check(elaris_ladybird_create_view(bridge, main_view_id, &view), "create view") ||
        !check(elaris_ladybird_resize(view, 800, 600, 1), "resize view"))
        return 1;

    Page page{bridge, view, events};
    bool passed = isolated_script_changes_the_dom_and_stays_private(page, server) &&
                  a_once_listener_can_be_added_again(page, server) &&
                  a_document_that_moved_on_is_left_alone(page, server) &&
                  a_request_for_a_document_replaced_at_the_same_url_is_refused(page, server) &&
                  revoking_stops_a_script_that_is_still_running(page, server) &&
                  a_request_from_before_the_revocation_is_ignored(page, server) &&
                  a_half_valid_request_runs_nothing(page, server) && a_string_timer_is_refused(page, server) &&
                  revoking_stops_work_the_extension_world_does_not_track(page, server) &&
                  revoking_reaches_every_web_content_process(bridge, events, server) &&
                  malformed_requests_are_refused(page) && a_page_revoked_before_it_commits_does_not_run(page);

    elaris_ladybird_destroy_view(view);
    elaris_ladybird_destroy(bridge);
    std::cout << (passed ? "extension worlds: all checks passed\n" : "extension worlds: FAILED\n");
    return passed ? 0 : 1;
}
