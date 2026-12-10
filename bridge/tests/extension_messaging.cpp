// Runs chrome.runtime messaging against the real engine: content scripts, an extension page and the extension's
// background service worker message each other through the browser process, which stamps who sent what, wakes a
// sleeping worker, and refuses everything a compromised renderer could forge.
//
// Observation: the worker and the extension page report by fetching `/report?key=value` from their own package, which
// the resource provider counts. A content script reports by setting the title of the page it runs in. Each negative
// check has a positive control next to it, so silence means refusal and not a dead channel.

#include <elaris_ladybird.h>

#include <algorithm>
#include <arpa/inet.h>
#include <atomic>
#include <cctype>
#include <charconv>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <map>
#include <netinet/in.h>
#include <regex>
#include <string>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

#include "dev_options.h"

namespace {

constexpr char const* extension_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
constexpr char const* extension_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
constexpr char const* manifest_a = R"({"manifest_version":3,"name":"Runtime test","version":"1.2.3"})";
constexpr char const* manifest_b = R"({"manifest_version":3,"name":"Other","version":"9.9.9"})";
// The third extension has the `storage` permission, as the host grants it.
constexpr char const* extension_c = "cccccccccccccccccccccccccccccccc";
constexpr char const* manifest_c = R"({"manifest_version":3,"name":"Storage test","version":"1"})";
constexpr char const* granted_storage = R"(["storage","tabs","windows"])";
constexpr char const* script_policy = "script-src 'self'; object-src 'self'";
constexpr uint64_t web_view_id = 1;
constexpr uint64_t extension_view_id = 2;

// The worker's script. One `R` per observation; `worker.got` counts every message that reaches an onMessage listener.
constexpr char const* worker_script = R"(
const R = (k, v) => fetch('/report?' + encodeURIComponent(k) + '=' + encodeURIComponent(v), { mode: 'no-cors' }).catch(() => {});
R('WHO.started', typeof chrome + ':' + typeof chrome.runtime.sendMessage);
chrome.runtime.onMessage.addListener((m, s, send) => {
    R('WHO.got', m && m.t);
    if (!m) return;
    if (m.t === 'echo') { send({ echo: m.v, sender: s }); return; }
    if (m.t === 'async') { setTimeout(() => send({ late: m.v }), 50); return true; }
    if (m.t === 'poke') { chrome.runtime.sendMessage({ t: 'toPage' }).then((r) => R('WHO.topage', JSON.stringify(r))); return; }
});
chrome.runtime.onConnect.addListener((p) => {
    R('WHO.connect', p.name + ' ' + p.sender.id);
    p.onMessage.addListener((m) => {
        // p7 only listens: only the messages arriving can be what keeps the worker alive.
        if (p.name === 'p7') return;
        if (m && m.ticks) {
            let n = 0;
            const timer = setInterval(() => { p.postMessage({ back: 'tick' + (++n) }); if (n === m.ticks) clearInterval(timer); }, 100);
            return;
        }
        p.postMessage({ back: m });
    });
    p.onDisconnect.addListener(() => R('WHO.port', 'disconnected ' + p.name));
});
chrome.action.onClicked.addListener(() => {
    chrome.action.openPopup().then(() => R('WHO.openPopup', 'resolved'), (e) => R('WHO.openPopup', 'rejected ' + e.message));
});
chrome.runtime.onInstalled.addListener((d) => R('WHO.onInstalled', JSON.stringify(d)));
chrome.runtime.onStartup.addListener(() => R('WHO.onStartup', '1'));
)";

// The storage extension's worker: it listens for changes and does what a message asks of the store.
constexpr char const* storage_worker_script = R"(
const R = (k, v) => fetch('/report?' + encodeURIComponent(k) + '=' + encodeURIComponent(v), { mode: 'no-cors' }).catch(() => {});
chrome.action.onClicked.addListener((tab) => R('wc.action', JSON.stringify(tab)));
chrome.tabs.onActivated.addListener((info) => R('wc.activated', JSON.stringify(info)));
chrome.tabs.onUpdated.addListener((id, change, tab) => R('wc.updated', JSON.stringify([id, change, tab])));
chrome.tabs.onRemoved.addListener((id, info) => R('wc.removed', JSON.stringify([id, info])));
chrome.windows.onFocusChanged.addListener((id) => R('wc.focus', String(id)));
chrome.storage.onChanged.addListener((c, a) => R('wc.changed', a + JSON.stringify(c)));
chrome.runtime.onMessage.addListener((m) => {
    if (m.t === 'setsession') chrome.storage.session.set({ k: 2 }).then(() => R('wc.done', 'session'));
    if (m.t === 'setlocal') chrome.storage.local.set({ k: 3 }).then(() => R('wc.done', 'local'));
    if (m.t === 'host') {
        R('host.shape', [typeof chrome.tabs.query, typeof chrome.windows.getAll, chrome.tabs.TAB_ID_NONE,
                         chrome.windows.WINDOW_ID_NONE, chrome.windows.WINDOW_ID_CURRENT, typeof chrome.tabs.captureVisibleTab].join(' '));
        chrome.tabs.query({ active: true, windowId: undefined }).then((r) => R('host.query', JSON.stringify(r)));
        chrome.tabs.get(99).then(() => R('host.get', 'resolved'), (e) => R('host.get', 'rejected ' + e.message));
        chrome.windows.getAll({ populate: true }, (r) => R('host.windows', JSON.stringify(r) + ' ' + String(chrome.runtime.lastError)));
        chrome.tabs.update(7, { muted: true }, undefined);
    }
});
R('wc.started', typeof chrome.storage + ':' + typeof chrome.storage.session.setAccessLevel);
)";

constexpr char const* page_html = "<!doctype html><title>ext</title><script src=\"page.js\"></script>";
constexpr char const* action_popup_html = "<!doctype html><title>popup</title><script src=\"action.js\"></script>";
constexpr char const* action_popup_script = R"(
document.title = 'action-started';
chrome.action.openPopup().then(() => { document.title = 'action-opened'; }, () => { document.title = 'action-rejected'; });
)";
constexpr char const* page_script = R"(
const R = (k, v) => fetch('/report?' + encodeURIComponent(k) + '=' + encodeURIComponent(v), { mode: 'no-cors' }).catch(() => {});
R('page.id', chrome.runtime.id);
R('page.url', chrome.runtime.getURL('/x.html'));
chrome.runtime.onMessage.addListener((m, s, send) => {
    R('page.got', m && m.t);
    if (m && m.t === 'toPage') send({ page: 'here', from: s.id === chrome.runtime.id });
});
// Only the `p6` connection is taken, so that the page is not a second receiver of every other test's connection.
chrome.runtime.onConnect.addListener((port) => {
    if (port.name !== 'p6') return port.disconnect();
    const got = [];
    port.onMessage.addListener((m) => { got.push(m); R('page.port', port.name + ' ' + got.join(',')); });
});
chrome.runtime.sendMessage({ t: 'echo', v: 'fromPage' }).then((r) => R('page.echo', r.echo + ' ' + r.sender.url));
chrome.runtime.getContexts({}).then((c) => R('page.contexts', c.map((x) => x.contextType).sort().join(',')));
)";

std::string replace_all(std::string text, std::string const& from, std::string const& to) {
    for (size_t at = 0; (at = text.find(from, at)) != std::string::npos; at += to.size())
        text.replace(at, from.size(), to);
    return text;
}

// encodeURIComponent, so a report can be looked for as the worker sent it.
std::string enc(std::string_view text) {
    std::string out;
    for (unsigned char c : text) {
        if (isalnum(c) || strchr("-_.!~*'()", c))
            out += static_cast<char>(c);
        else {
            char buffer[4];
            snprintf(buffer, sizeof buffer, "%%%02X", c);
            out += buffer;
        }
    }
    return out;
}

struct Provider {
    struct File {
        std::string type;
        std::string body;
    };
    std::map<std::string, File> files;
    std::vector<std::string> reports_seen;
    std::string headers;

    unsigned reports(std::string_view needle) const {
        unsigned count = 0;
        for (auto const& url : reports_seen) {
            if (url.find(needle) != std::string::npos)
                ++count;
        }
        return count;
    }
};

int32_t provide(void* context, ElarisExtensionResourceRequest const* request, ElarisExtensionResource* out) {
    auto& provider = *static_cast<Provider*>(context);
    std::string url = request->url;
    if (url.find("/report?") != std::string::npos) {
        provider.reports_seen.push_back(url);
        out->headers_json = R"([["Content-Type","text/plain"]])";
        out->body = reinterpret_cast<uint8_t const*>("ok");
        out->body_len = 2;
        return 0;
    }
    auto file = provider.files.find(url);
    if (file == provider.files.end())
        return 1;
    provider.headers = std::string(R"([["Content-Type",")") + file->second.type + R"("],["Content-Security-Policy",")" +
                       script_policy + R"("]])";
    out->headers_json = provider.headers.c_str();
    out->body = reinterpret_cast<uint8_t const*>(file->second.body.data());
    out->body_len = file->second.body.size();
    return 0;
}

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
        thread = std::thread([this] {
            while (!stop) {
                int client = accept(listener, nullptr, nullptr);
                if (client < 0)
                    break;
                char request[2048];
                recv(client, request, sizeof request, 0);
                std::string body = "<!doctype html><title>web</title><body>web";
                auto response =
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: " +
                    std::to_string(body.size()) + "\r\nConnection: close\r\n\r\n" + body;
                send(client, response.data(), response.size(), 0);
                close(client);
            }
        });
        return true;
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
    std::string url(char const* path = "/") const {
        return "http://127.0.0.1:" + std::to_string(port) + path;
    }
};

struct Events {
    std::map<uint64_t, std::string> title;
    std::map<uint64_t, unsigned> loads;
    std::map<uint64_t, std::string> probes;
    std::vector<std::pair<std::string, uint32_t>> workers;
    std::map<uint64_t, int32_t> answers;
    std::map<uint64_t, std::pair<int32_t, int32_t>> popup_sizes;
    unsigned reloads = 0;
};

void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    if (event->kind == ELARIS_LADYBIRD_TITLE)
        events.title[event->view_id] = event->text ? event->text : "";
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_PROBE)
        events.probes[event->request_id] = event->text ? event->text : "";
    else if (event->kind == ELARIS_LADYBIRD_LOADING && !event->value)
        ++events.loads[event->view_id];
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_WORKER)
        events.workers.emplace_back(event->text ? event->text : "", static_cast<uint32_t>(event->value));
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_EVENT)
        events.answers[event->request_id] = event->value;
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_POPUP_SIZE)
        events.popup_sizes[event->view_id] = {event->width, event->height};
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_RELOAD)
        ++events.reloads;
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

struct Fixture {
    ElarisLadybird* bridge;
    ElarisLadybirdView* web;
    ElarisLadybirdView* ext;
    Provider& provider;
    Events& events;
    Server& server;
    uint64_t next_probe = 1000;

    bool report(std::string const& needle, int seconds = 10) {
        return wait_until(bridge, std::chrono::seconds(seconds), [&] { return provider.reports(needle) > 0; }) ||
               fail("no report of " + needle);
    }
    bool no_report(std::string const& needle, char const* why) {
        settle(bridge, std::chrono::milliseconds(700));
        return provider.reports(needle) == 0 || fail(std::string(why) + " (" + needle + ")");
    }
    bool load(ElarisLadybirdView* view, uint64_t id, std::string const& url) {
        auto before = events.loads[id];
        return check(elaris_ladybird_load(view, url.c_str()), "load") &&
               wait_until(bridge, std::chrono::seconds(30), [&] { return events.loads[id] > before; });
    }
    bool reload_web_page() {
        return load(web, web_view_id, server.url("/"));
    }
    // Runs a content script of `extension` in the document the web view shows now.
    bool run_script(char const* extension, std::string_view script, char const* manifest = manifest_a,
                    char const* apis = nullptr, char const* environment = nullptr) {
        uint64_t ns = 0, local = 0;
        if (!check(elaris_ladybird_view_document_id(web, &ns, &local), "document id") ||
            !check(elaris_ladybird_extension_register(bridge, extension, 1, manifest, 1, apis), "register") ||
            (environment &&
             !check(elaris_ladybird_extension_set_environment(bridge, extension, 1, environment), "set environment")))
            return false;
        auto request = std::string(R"({"op":"run","extension":")") + extension +
                       R"(","generation":1,"document":{"namespace":)" + std::to_string(ns) + R"(,"local":)" +
                       std::to_string(local) + R"(},"scripts":[{"name":"cs.js","source":")" + escape(script) +
                       R"("}]})";
        return check(elaris_ladybird_extension_run(web, request.c_str()), "run");
    }
    // The title the content script sets, which begins with `tag`.
    bool title(std::string const& tag, std::string& out, int seconds = 10) {
        if (!wait_until(bridge, std::chrono::seconds(seconds),
                        [&] { return events.title[web_view_id].starts_with(tag); })) {
            for (auto const& seen : provider.reports_seen)
                std::cerr << "  report: " << seen << '\n';
            return fail("the content script did not report " + tag + "; title was '" + events.title[web_view_id] + "'");
        }
        out = events.title[web_view_id];
        return true;
    }
    bool script_title(std::string const& tag, std::string_view script, std::string& out) {
        events.title[web_view_id].clear();
        return run_script(extension_a, script) && title(tag, out);
    }
    // What a probed renderer reported; empty text with `answered` false if it said nothing.
    bool probe(ElarisLadybirdView* view, char const* action, uint64_t context, uint64_t port, std::string const& text,
               std::string& out) {
        auto id = ++next_probe;
        if (!check(elaris_ladybird_extension_probe_messaging(view, id, action, context, port, text.c_str()), "probe"))
            return false;
        if (!wait_until(bridge, std::chrono::seconds(10), [&] { return events.probes.count(id) > 0; }))
            return fail(std::string("the renderer did not report the ") + action + " probe");
        out = events.probes[id];
        return true;
    }
    // The same, from the extension's background worker.
    bool probe_worker(char const* extension, char const* action, uint64_t context, uint64_t port,
                      std::string const& text, std::string& out) {
        auto id = ++next_probe;
        if (!check(elaris_ladybird_extension_probe_worker_messaging(bridge, extension, id, action, context, port,
                                                                    text.c_str()),
                   "worker probe"))
            return false;
        if (!wait_until(bridge, std::chrono::seconds(10), [&] { return events.probes.count(id) > 0; }))
            return fail(std::string("the worker did not report the ") + action + " probe");
        out = events.probes[id];
        return true;
    }
    bool worker_stopped(char const* extension) {
        return wait_until(bridge, std::chrono::seconds(15),
                          [&] { return info(extension).state == ELARIS_EXTENSION_WORKER_STOPPED; });
    }
    bool running(char const* extension) {
        return wait_until(bridge, std::chrono::seconds(20), [&] {
            ElarisExtensionWorkerInfo info{};
            return elaris_ladybird_extension_worker_info(bridge, extension, &info) == 0 &&
                   info.state == ELARIS_EXTENSION_WORKER_RUNNING;
        });
    }
    ElarisExtensionWorkerInfo info(char const* extension) {
        ElarisExtensionWorkerInfo info{};
        if (elaris_ladybird_extension_worker_info(bridge, extension, &info) != 0)
            info = {};
        return info;
    }
};

bool contains(std::string const& text, std::string_view part) {
    return text.find(part) != std::string::npos;
}

// ---------------------------------------------------------------------------------------------------------------------

bool a_content_script_has_the_messaging_half_of_runtime_and_nothing_else(Fixture& f) {
    if (!f.reload_web_page())
        return fail("the web page did not load");
    std::string title;
    if (!f.script_title(
            "cs0 ",
            "const r = chrome.runtime;"
            "document.title = 'cs0 ' + [typeof r.sendMessage, typeof r.connect, typeof r.onMessage, typeof r.onConnect,"
            "typeof r.getURL, typeof r.getContexts, typeof r.reload, typeof r.onInstalled, typeof r.sendNativeMessage,"
            "typeof r.onMessageExternal, typeof chrome.tabs, typeof chrome.storage, r.id, r.getURL('/a/b.png'),"
            "r.getManifest().version, typeof r.lastError].join(' ');",
            title))
        return false;
    auto expected = std::string("cs0 function function object object function undefined undefined undefined undefined "
                                "undefined undefined undefined ") +
                    extension_a + " chrome-extension://" + extension_a + "/a/b.png 1.2.3 undefined";
    return title == expected || fail("a content script's runtime was not as expected: '" + title + "'");
}

// What the browser process resolved, as the renderer-side bindings are given it. `dyn/*` is named by the dynamic host.
constexpr char const* dynamic_host = "11111111-2222-4333-8444-555555555555";
constexpr char const* environment_json =
    R"({"dynamic":{"host":"11111111-2222-4333-8444-555555555555","patterns":["dyn/*","logo.png"]},)"
    R"("i18n":{"ui_language":"en-GB","accept_languages":["en-GB","en"],"messages":{)"
    R"("hello":"Hello","greeting":"Hi $1 and $2","dollars":"Price: $$5 and $$$$ done","trailing":"cost 5$","lt":"a<b $1",)"
    R"("@@ui_locale":"en_GB","@@bidi_dir":"ltr"}}})";

bool get_url_names_dynamic_resources_by_the_dynamic_host_and_nothing_else_by_it(Fixture& f) {
    if (!f.reload_web_page())
        return fail("the web page did not load");
    f.events.title[web_view_id].clear();
    std::string title;
    if (!f.run_script(
            extension_a,
            "const u = chrome.runtime.getURL;"
            "document.title = 'url ' + [u('dyn/a.js'), u('/dyn/b.png?x=1#y'), u('logo.png'), u('x.js'), u('dyn'),"
            "u(''), u('DYN/a.js'), u('dyn/%61.js')].join(' ');",
            manifest_a, nullptr, environment_json) ||
        !f.title("url ", title))
        return false;
    auto id = std::string("chrome-extension://") + extension_a + "/";
    auto dynamic = std::string("chrome-extension://") + dynamic_host + "/";
    auto expected = "url " + dynamic + "dyn/a.js " + dynamic + "dyn/b.png?x=1#y " + dynamic + "logo.png " + id +
                    "x.js " + id + "dyn " + id + " " + id + "DYN/a.js " + dynamic + "dyn/%61.js";
    if (title != expected)
        return fail("getURL named a resource wrongly: '" + title + "'");
    // Without an environment (not yet delivered, or an extension with nothing dynamic) every name is the ID's.
    // A context keeps the environment it was created with, so the second registration needs a fresh document.
    if (!f.reload_web_page())
        return fail("the web page did not reload");
    f.events.title[web_view_id].clear();
    return f.run_script(extension_a, "document.title = 'url2 ' + chrome.runtime.getURL('dyn/a.js');") &&
           f.title("url2 ", title) &&
           (title == "url2 " + id + "dyn/a.js" || fail("without an environment getURL did not use the ID: " + title));
}

bool chrome_i18n_answers_as_chromium_does(Fixture& f) {
    if (!f.reload_web_page())
        return fail("the web page did not load");
    f.events.title[web_view_id].clear();
    std::string title;
    // (document.title collapses runs of spaces.) The same calls, and the answers Chromium 159 gave, as in
    // `tools/extension-compat/i18n-probe/chromium-159-en-GB.json`.
    if (!f.run_script(
            extension_a,
            "document.title = 'i18n-started';"
            "try {"
            "const m = (...a) => { try { const v = chrome.i18n.getMessage(...a); return v === undefined ? 'undef' : "
            "'[' + v + ']'; }"
            "catch (e) { return 'threw:' + e.message.split(':')[1].trim(); } };"
            "const parts = [m('hello'), m('HELLO'), m('missing'), m('greeting', ['Ann', 3]), m('greeting', 'Ann'), "
            "m('greeting'),"
            "m('greeting', 7), m('greeting', null), m('greeting', {a: 1}), m('greeting', [{a: 1}, null]), "
            "m('dollars'), m('trailing'),"
            "m('hello', ['1','2','3','4','5','6','7','8','9','10']), m('lt', ['<x>'], {escapeLt: true}), m('lt', "
            "['<x>']),"
            "m('@@ui_locale'), m('@@UI_LOCALE'), m('@@bidi_dir'), m('@@nope'), m(), m(5), m('hello', 'a', 'b'),"
            "chrome.i18n.getUILanguage(), typeof chrome.i18n.detectLanguage, "
            "Object.keys(chrome.i18n).sort().join(',')];"
            "let order = ''; const viaCallback = new Promise((r) => chrome.i18n.getAcceptLanguages((v) => { order += "
            "'cb'; r(v); }));"
            "order += 'sync';"
            "Promise.all([chrome.i18n.getAcceptLanguages(), viaCallback]).then(([p, c]) =>"
            "document.title = 'i18n ' + parts.join(' ') + ' ' + p.join(',') + ' ' + c.join(',') + ' ' + order);"
            "} catch (e) { document.title = 'i18n THREW ' + e; }",
            manifest_a, nullptr, environment_json) ||
        !f.title("i18n ", title))
        return false;
    auto expected = std::string("i18n [Hello] [Hello] [] [Hi Ann and 3] [Hi Ann and ] [Hi and ] [Hi and ] [Hi and ] "
                                "[Hi and ] [Hi [object Object] and null] [Price: $5 and $$$ done] [cost 5] undef "
                                "[a&lt;b <x>] [a<b <x>] [en_GB] [en_GB] [ltr] [] threw:No matching signature. "
                                "threw:No matching signature. threw:No matching signature. en-GB undefined "
                                "getAcceptLanguages,getMessage,getUILanguage en-GB,en en-GB,en synccb");
    return title == expected ||
           fail("chrome.i18n answered unexpectedly:\n  got      '" + title + "'\n  expected '" + expected + "'");
}

bool chrome_i18n_exists_without_an_environment_and_in_the_web_page_not_at_all(Fixture& f) {
    if (!f.reload_web_page())
        return fail("the web page did not load");
    f.events.title[web_view_id].clear();
    std::string title;
    if (!f.run_script(
            extension_a,
            "document.title = 'bare ' + [typeof chrome.i18n, JSON.stringify(chrome.i18n.getMessage('hello')),"
            "JSON.stringify(chrome.i18n.getUILanguage()), JSON.stringify(chrome.runtime.getURL('x'))].join(' ');") ||
        !f.title("bare ", title))
        return false;
    auto expected = std::string("bare object \"\" \"\" \"chrome-extension://") + extension_a + "/x\"";
    return title == expected || fail("chrome.i18n without an environment: '" + title + "'");
}

bool the_web_page_itself_has_no_chrome(Fixture& f) {
    // The page's own world, as a website's script sees it, while the extension's world has it: the page changes the
    // title from its own script by a link it follows; here the page reports through the DOM the content script wrote.
    std::string title;
    return f.script_title("cs1 ",
                          "const s = document.createElement('script');"
                          "s.textContent = 'document.documentElement.dataset.web = typeof chrome + typeof browser;';"
                          "document.documentElement.appendChild(s);"
                          "document.title = 'cs1 ' + document.documentElement.dataset.web + ' ' + typeof chrome;",
                          title) &&
           (title == "cs1 undefinedundefined object" || fail("the web page has `chrome`: '" + title + "'"));
}

bool a_content_script_gets_an_answer_from_the_worker_with_the_senders_identity(Fixture& f) {
    std::string title;
    if (!f.script_title("cs2 ",
                        "chrome.runtime.sendMessage({t:'echo', v:[1,{a:2}]}, (r) => {"
                        "document.title = 'cs2 ' + JSON.stringify(r) + ' err=' + chrome.runtime.lastError; });",
                        title))
        return false;
    if (!contains(title, R"("echo":[1,{"a":2}])") || !contains(title, std::string(R"("id":")") + extension_a + "\"") ||
        !contains(title, R"("documentLifecycle":"active")") || !contains(title, R"("frameId":0)") ||
        !contains(title, "127.0.0.1") || !title.ends_with("err=undefined"))
        return fail("the worker's answer or the sender it saw was wrong: " + title);
    if (contains(title, R"("tab")"))
        return fail("a sender carries a tab, which Elaris has no ids for");
    if (!contains(title, R"("documentId":")"))
        return fail("a sender carries no document id");
    return true;
}

bool promises_async_replies_and_unanswered_messages_behave_as_in_chrome(Fixture& f) {
    std::string title;
    if (!f.script_title("cs3 ",
                        "chrome.runtime.sendMessage({t:'async', v:5}).then((r) => { document.title = 'cs3 ' + "
                        "JSON.stringify(r); });",
                        title) ||
        title != R"(cs3 {"late":5})")
        return fail("an asynchronous reply did not arrive through a promise: " + title);
    // Nobody answers: a callback is told the port closed; a promise resolves with nothing.
    if (!f.script_title("cs4 ",
                        "chrome.runtime.sendMessage({t:'silent'}, (r) => { document.title = 'cs4 ' + r + ' ' + "
                        "chrome.runtime.lastError.message; });",
                        title) ||
        title != "cs4 undefined The message port closed before a response was received.")
        return fail("an unanswered message did not set lastError for a callback: " + title);
    if (!f.script_title(
            "cs5 ", "chrome.runtime.sendMessage({t:'silent'}).then((r) => { document.title = 'cs5 ' + r; });", title) ||
        title != "cs5 undefined")
        return fail("an unanswered message did not resolve a promise with nothing: " + title);
    // undefined is null, as in Chrome.
    if (!f.script_title(
            "cs6 ", "chrome.runtime.sendMessage(undefined, (r) => { document.title = 'cs6 ' + JSON.stringify(r); });",
            title))
        return false;
    return f.report("worker.got=null") || fail("a message of undefined did not reach the worker as null");
}

bool invalid_calls_fail_as_in_chrome(Fixture& f) {
    std::string title;
    if (!f.script_title("cs7 ",
                        "try { chrome.runtime.sendMessage(); } catch (e) { document.title = 'cs7 ' + e.message; }",
                        title) ||
        title != "cs7 Error in invocation of runtime.sendMessage(optional string extensionId, any message, optional "
                 "object options, "
                 "optional function callback): No matching signature.")
        return fail("sendMessage() with nothing did not throw as in Chrome: " + title);
    // A circular structure, a BigInt and a function are all the message that could not be serialized, reported against
    // the call as a live Chrome run does.
    if (!f.script_title("cs8 ",
                        "const c = {}; c.c = c; try { chrome.runtime.sendMessage(c); } catch (e) { document.title = "
                        "'cs8 ' + e.name; }",
                        title) ||
        title != "cs8 TypeError")
        return fail("a circular message was not refused with a TypeError: " + title);
    if (!f.script_title("cs8b ",
                        "try { chrome.runtime.sendMessage(() => 1, () => {}); document.title = 'cs8b sent'; } catch "
                        "(e) { document.title = 'cs8b ' + e.message; }",
                        title) ||
        title != "cs8b Error in invocation of runtime.sendMessage(optional string extensionId, any message, optional "
                 "object options, optional function callback): Could not serialize message.")
        return fail("a function message was not refused as in Chrome: " + title);
    if (!f.script_title(
            "cs9 ", "try { chrome.runtime.sendMessage(() => 1); } catch (e) { document.title = 'cs9 ' + e.message; }",
            title))
        return false;
    // The same live run: a listener that is not a function is ignored, a second argument is a filter these events do
    // not have, and a port reports an unserializable message as a plain Error.
    if (!f.script_title(
            "cs9b ",
            "{ const r = []; const e = chrome.runtime.onMessage;"
            " try { e.addListener(); e.addListener('x'); r.push('ignored'); } catch (x) { r.push(x.message); }"
            " try { e.addListener(() => 1, 2); } catch (x) { r.push(x.message); }"
            " const c = {}; c.c = c; const p = chrome.runtime.connect({name: 'p9'});"
            " try { p.postMessage(c); } catch (x) { r.push(x.name + ' ' + x.message); }"
            " document.title = 'cs9b ' + r.join('|'); }",
            title) ||
        title != "cs9b ignored|This event does not support filters|Error Could not serialize message.")
        return fail("listener and port serialization errors differ from Chrome: " + title);
    return true;
}

bool a_message_for_another_extension_is_refused_and_never_delivered(Fixture& f) {
    std::string title;
    auto script = std::string("chrome.runtime.sendMessage('") + extension_b +
                  "', {t:'toB'}, (r) => { document.title = 'cs10 ' + chrome.runtime.lastError.message; });";
    if (!f.script_title("cs10 ", script, title) ||
        title != "cs10 Could not establish connection. Receiving end does not exist.")
        return fail("a message to another extension was not refused with receiver-not-found: " + title);
    return f.no_report("workerB.got=toB", "extension B's worker heard a message from extension A");
}

bool ports_carry_messages_and_tell_the_other_end_when_they_close(Fixture& f) {
    std::string title;
    if (!f.script_title("cs11 ",
                        "const p = chrome.runtime.connect({name: 'p1'});"
                        "p.onMessage.addListener((m) => { document.title = 'cs11 ' + JSON.stringify(m) + ' ' + p.name; "
                        "p.disconnect(); });"
                        "p.postMessage('hi');",
                        title) ||
        title != R"(cs11 {"back":"hi"} p1)")
        return fail("a port did not round trip: " + title);
    if (!f.report(std::string("worker.connect=") + enc(std::string("p1 ") + extension_a)))
        return false;
    return f.report("worker.port=" + enc("disconnected p1")) || fail("the worker was not told the port closed");
}

bool an_extension_page_and_the_worker_message_each_other(Fixture& f) {
    if (!f.load(f.ext, extension_view_id, std::string("chrome-extension://") + extension_a + "/ext.html"))
        return fail("the extension page did not load");
    if (!f.report(std::string("page.id=") + extension_a) ||
        !f.report("page.url=" + enc(std::string("chrome-extension://") + extension_a + "/x.html")) ||
        !f.report("page.echo=fromPage"))
        return false;
    // Chrome's own names: the page is a TAB, the service worker BACKGROUND, and a content script is neither.
    if (!f.report("page.contexts=" + enc("BACKGROUND,TAB")))
        return false;
    // The worker sends to the extension's pages: the page answers, and the content script's own context is not one.
    std::string title;
    if (!f.reload_web_page() ||
        !f.script_title("cs12 ", "chrome.runtime.sendMessage({t:'poke'}); document.title = 'cs12 sent';", title))
        return false;
    return f.report("worker.topage=" + enc(R"({"page":"here","from":true})")) ||
           fail("the worker did not reach the extension page");
}

bool lifecycle_events_reach_listeners_once_and_a_wake_is_not_one(Fixture& f) {
    uint64_t id = 0;
    if (!check(elaris_ladybird_extension_runtime_event(f.bridge, extension_a, ELARIS_EXTENSION_RUNTIME_INSTALLED,
                                                       R"({"reason":"install"})", &id),
               "onInstalled") ||
        !f.report("worker.onInstalled=" + enc(R"({"reason":"install"})")))
        return fail("onInstalled did not reach the worker");
    if (!check(elaris_ladybird_extension_runtime_event(f.bridge, extension_a, ELARIS_EXTENSION_RUNTIME_STARTUP, nullptr,
                                                       &id),
               "onStartup") ||
        !f.report("worker.onStartup=1"))
        return fail("onStartup did not reach the worker");
    // Details that are not an object are refused before anything is sent.
    if (elaris_ladybird_extension_runtime_event(f.bridge, extension_a, ELARIS_EXTENSION_RUNTIME_INSTALLED, "[1]",
                                                &id) == 0)
        return fail("onInstalled with details that are not an object was accepted");
    return true;
}

bool browser_events_reach_the_worker_with_chrome_listener_arguments(Fixture& f) {
    uint64_t id = 0;
    auto dispatch = [&](uint32_t kind, char const* details, std::string_view expected) {
        return check(elaris_ladybird_extension_runtime_event(f.bridge, extension_c, kind, details, &id),
                     "browser event") &&
               f.report(std::string("wc.") + std::string(expected));
    };
    return dispatch(ELARIS_EXTENSION_RUNTIME_ACTION_CLICKED, R"({"id":7,"windowId":11})",
                    "action=%7B%22id%22%3A7%2C%22windowId%22%3A11%7D") &&
           dispatch(ELARIS_EXTENSION_TABS_ACTIVATED, R"([{"tabId":7,"windowId":11}])",
                    "activated=%7B%22tabId%22%3A7%2C%22windowId%22%3A11%7D") &&
           dispatch(ELARIS_EXTENSION_TABS_UPDATED, R"([7,{"title":"T"},{"id":7,"windowId":11}])",
                    "updated=%5B7%2C%7B%22title%22%3A%22T%22%7D%2C%7B%22id%22%3A7%2C%22windowId%22%3A11%7D%5D") &&
           dispatch(ELARIS_EXTENSION_TABS_REMOVED, R"([7,{"windowId":11,"isWindowClosing":false}])",
                    "removed=%5B7%2C%7B%22windowId%22%3A11%2C%22isWindowClosing%22%3Afalse%7D%5D") &&
           dispatch(ELARIS_EXTENSION_WINDOWS_FOCUS_CHANGED, R"([11])", "focus=11");
}

bool a_message_wakes_a_stopped_worker_and_a_wake_fires_no_lifecycle_event(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits"))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(15),
                    [&] { return f.info(extension_a).state == ELARIS_EXTENSION_WORKER_STOPPED; }))
        return fail("the idle worker was not stopped");
    auto starts = f.info(extension_a).starts;
    auto installed = f.provider.reports("worker.onInstalled=");
    auto startup = f.provider.reports("worker.onStartup=");
    if (!f.reload_web_page())
        return fail("the web page did not load");
    std::string title;
    if (!f.script_title("cs13 ",
                        "chrome.runtime.sendMessage({t:'echo', v:'wake'}, (r) => { document.title = 'cs13 ' + "
                        "JSON.stringify(r.echo); });",
                        title) ||
        title != R"(cs13 "wake")")
        return fail("a message to a stopped worker was not answered: " + title);
    if (f.info(extension_a).starts != starts + 1)
        return fail("the message did not start the worker exactly once");
    settle(f.bridge, std::chrono::milliseconds(500));
    if (f.provider.reports("worker.onInstalled=") != installed || f.provider.reports("worker.onStartup=") != startup)
        return fail("waking the worker fired a lifecycle event");
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

bool a_port_ends_when_its_document_goes_away(Fixture& f) {
    std::string title;
    if (!f.script_title(
            "cs14 ", "const p = chrome.runtime.connect({name: 'p2'}); p.postMessage(1); document.title = 'cs14 open';",
            title) ||
        !f.report("worker.connect=" + enc(std::string("p2 ") + extension_a)))
        return false;
    if (f.provider.reports("worker.port=" + enc("disconnected p2")) != 0)
        return fail("the port closed before its document went away");
    if (!f.reload_web_page())
        return fail("the web page did not navigate");
    return f.report("worker.port=" + enc("disconnected p2")) || fail("navigating did not close the document's port");
}

// The id of a context of `kind` (0 content script, 1 extension page, 2 service worker) that a process reports holding.
bool context_of(std::string const& diagnostics, int kind, uint64_t& id) {
    std::regex object(R"(\{[^{}]*\})");
    auto wanted = std::regex(std::string(R"("kind":)") + std::to_string(kind) + R"([,}])");
    for (std::sregex_iterator it(diagnostics.begin(), diagnostics.end(), object), end; it != end; ++it) {
        auto text = it->str();
        std::smatch number;
        if (std::regex_search(text, wanted) && std::regex_search(text, number, std::regex(R"("id":(\d+))"))) {
            id = std::stoull(number[1]);
            return true;
        }
    }
    return false;
}

bool a_compromised_renderer_cannot_forge_contexts_ports_or_messages(Fixture& f) {
    if (!f.reload_web_page())
        return fail("the web page did not load");
    // Make the content-script context, and learn its id from the renderer's own view of it.
    std::string title, report;
    if (!f.script_title("cs15 ", "document.title = 'cs15 up ' + typeof chrome.runtime.id;", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t mine = 0;
    if (!context_of(report, 0, mine))
        return fail("the renderer has no content-script context: " + report);

    // A context id nobody was given.
    if (!f.probe(f.web, "open_channel", 987654321, 1, R"({"t":"forged1"})", report) ||
        !f.no_report("worker.got=forged1", "a message on a context id that was never issued was delivered"))
        return false;
    // Another process's context: the extension page's renderer names the web renderer's context.
    if (!f.probe(f.ext, "open_channel", mine, 1, R"({"t":"stolen"})", report) ||
        !f.no_report("worker.got=stolen", "a renderer spoke for a context of another process"))
        return false;
    // Closing or ending another process's context does nothing to it.
    if (!f.probe(f.ext, "context_closed", mine, 0, "", report) || !f.probe(f.ext, "close_port", mine, 1, "", report))
        return false;
    // The control: the context's own renderer, with a fresh port id, is delivered.
    if (!f.probe(f.web, "open_channel", mine, 1000, R"({"t":"legit"})", report) || !f.report("worker.got=legit"))
        return fail("the owner's own request was refused, so the refusals above prove nothing");
    // Port ids only go up: reusing one, or going back, is refused.
    if (!f.probe(f.web, "open_channel", mine, 1000, R"({"t":"reused"})", report) ||
        !f.probe(f.web, "open_channel", mine, 999, R"({"t":"older"})", report) ||
        !f.no_report("worker.got=reused", "a port id was used twice") ||
        !f.no_report("worker.got=older", "a port id went backwards"))
        return false;
    // Text that is not JSON, and JSON nested to the depth that would exhaust a stack, never reach the worker or the
    // router.
    auto bomb = std::string(100000, '[');
    if (!f.probe(f.web, "open_channel", mine, 1001, "{", report) ||
        !f.probe(f.web, "open_channel", mine, 1002, bomb, report))
        return false;
    if (!f.probe(f.web, "open_channel", mine, 1003, R"({"t":"after"})", report) || !f.report("worker.got=after"))
        return fail("the browser did not survive malformed messages");
    // Another extension's id as the target is external messaging, which is not implemented.
    if (!f.probe(f.web, "open_channel_foreign", mine, 1004, extension_b, report) ||
        !f.no_report("workerB.got=", "a message was routed to another extension"))
        return false;
    // A website's document, asking for an extension context, gets none.
    uint64_t page_id = 0;
    if (!check(elaris_ladybird_view_page_id(f.web, &page_id), "page id") ||
        !f.probe(f.web, "open_context", 0, page_id, "", report) || report != "context 0")
        return fail("a website's document was given an extension context: " + report);
    // The forged port ids used up this context's own (ids only go up), so the browser's state is checked with a new
    // document of the same extension: every refusal above left the router, the worker and the other contexts working.
    if (!f.reload_web_page())
        return fail("the web page did not load again");
    if (!f.script_title(
            "cs16 ",
            "chrome.runtime.sendMessage({t:'echo', v:'still'}, (r) => { document.title = 'cs16 ' + r.echo; });",
            title) ||
        title != "cs16 still")
        return fail("the browser did not survive the forgeries");
    return true;
}

// The worker is as untrusted as a page: it names contexts and ports it was not given.
bool a_compromised_worker_cannot_forge_contexts_ports_or_messages(Fixture& f) {
    if (!f.running(extension_a))
        return fail("the worker is not running");
    if (!f.reload_web_page())
        return fail("the web page did not load");
    std::string title, report;
    if (!f.script_title("cs17 ", "document.title = 'cs17 up ' + typeof chrome.runtime.id;", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t content = 0, worker = 0;
    if (!context_of(report, 0, content))
        return fail("the renderer has no content-script context: " + report);
    if (!f.probe_worker(extension_a, "diagnostics", 0, 0, "", report) || !context_of(report, 2, worker))
        return fail("the worker holds no service-worker context: " + report);
    // A context id nobody was given.
    if (!f.probe_worker(extension_a, "open_channel", 987654321, 1, R"({"t":"wforged"})", report) ||
        !f.no_report("worker.got=wforged", "a worker spoke on a context id that was never issued"))
        return false;
    // A content script's context, which belongs to another process.
    if (!f.probe_worker(extension_a, "open_channel", content, 1, R"({"t":"wstolen"})", report) ||
        !f.no_report("worker.got=wstolen", "a worker spoke for a context of another process"))
        return false;
    if (!f.probe_worker(extension_a, "context_closed", content, 0, "", report))
        return false;
    // The control: the worker's own context is delivered (to the extension page, which is the one other receiver).
    // Earlier tests made this report too, so it is the count that must grow.
    unsigned before = f.provider.reports("page.got=toPage");
    if (!f.probe_worker(extension_a, "open_channel", worker, 5000, R"({"t":"toPage"})", report) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.provider.reports("page.got=toPage") > before; }))
        return fail("the worker's own request was refused, so the refusals above prove nothing");
    // Ids only go up.
    before = f.provider.reports("page.got=toPage");
    if (!f.probe_worker(extension_a, "open_channel", worker, 5000, R"({"t":"toPage"})", report) ||
        !f.probe_worker(extension_a, "open_channel", worker, 4999, R"({"t":"toPage"})", report))
        return false;
    settle(f.bridge, std::chrono::milliseconds(700));
    if (f.provider.reports("page.got=toPage") != before)
        return fail("a worker reused a port id or sent one that went backwards");
    // The worker still serves its extension afterwards.
    if (!f.reload_web_page() ||
        !f.script_title(
            "cs18 ",
            "chrome.runtime.sendMessage({t:'echo', v:'alive'}, (r) => { document.title = 'cs18 ' + r.echo; });",
            title) ||
        title != "cs18 alive")
        return fail("the worker did not survive the forgeries");
    return true;
}

// Listing contexts and asking for a reload are for pages and workers: a content script, which runs in a website's
// process, is refused both.
bool a_content_script_cannot_list_contexts_or_reload_the_extension(Fixture& f) {
    std::string title, report;
    if (!f.reload_web_page() || !f.script_title("cs19 ", "document.title = 'cs19 up';", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t content = 0, page = 0;
    if (!context_of(report, 0, content) || !f.probe(f.ext, "diagnostics", 0, 0, "", report) ||
        !context_of(report, 1, page))
        return fail("a context is missing: " + report);
    // The control: the extension page's own context is answered, and its reload is passed to the host.
    if (!f.probe(f.ext, "list_contexts", page, 0, "{}", report) || report == "(refused)" ||
        report.find("BACKGROUND") == std::string::npos)
        return fail("the extension page's list of contexts was refused: " + report);
    auto reloads = f.events.reloads;
    if (!f.probe(f.ext, "request_reload", page, 0, "", report) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.events.reloads > reloads; }))
        return fail("the extension page's reload did not reach the host");
    // The content script's context is refused both.
    if (!f.probe(f.web, "list_contexts", content, 0, "{}", report) || report != "(refused)")
        return fail("a content script listed contexts: " + report);
    reloads = f.events.reloads;
    if (!f.probe(f.web, "request_reload", content, 0, "", report))
        return false;
    settle(f.bridge, std::chrono::milliseconds(700));
    return f.events.reloads == reloads || fail("a content script reloaded the extension");
}

// An open port does not keep the worker alive, and ends with it: the other end hears, and cannot keep using it.
bool an_open_port_does_not_keep_the_worker_alive_and_closes_when_it_ends(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits") || !f.reload_web_page())
        return false;
    std::string title;
    if (!f.script_title("cs20 ",
                        "globalThis.p = chrome.runtime.connect({name: 'p4'}); p.onDisconnect.addListener(() => { "
                        "document.title = 'cs20 disconnected'; }); p.postMessage(1);"
                        " document.title = 'cs20 open';",
                        title) ||
        title != "cs20 open")
        return fail("the port did not open: " + title);
    if (!f.worker_stopped(extension_a))
        return fail("an open port kept the worker alive");
    if (!f.title("cs20 disconnected", title))
        return fail("the port's other end was not told the worker had ended");
    if (!f.script_title("cs21 ",
                        "try { globalThis.p.postMessage(2); document.title = 'cs21 sent'; } catch (e) { document.title "
                        "= 'cs21 ' + e.message; }",
                        title) ||
        !contains(title, "disconnected port"))
        return fail("a closed port accepted a message: " + title);
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

// What a sender posts on a connection while the worker is still starting is kept, and arrives in order after the
// connection.
bool a_connection_posted_to_while_the_worker_starts_loses_nothing(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits") ||
        !f.worker_stopped(extension_a) || !f.reload_web_page())
        return false;
    std::string title;
    if (!f.script_title("cs22 ",
                        "const got = []; const p = chrome.runtime.connect({name: 'p5'});"
                        " p.onMessage.addListener((m) => { got.push(m.back); if (got.length === 2) document.title = "
                        "'cs22 ' + got.join(','); });"
                        " p.postMessage('first'); p.postMessage('second');",
                        title) ||
        title != "cs22 first,second")
        return fail("messages posted while the worker started were not delivered in order: " + title);
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

// A connection made while the worker sleeps also reaches a page that is already listening. The page gets each message
// at once, while the worker starts, and the worker still gets all of them, in order, once it has the port.
bool a_connection_reaches_a_listening_page_while_the_worker_wakes(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits") ||
        !f.worker_stopped(extension_a) || !f.reload_web_page())
        return false;
    std::string title;
    if (!f.script_title("cs23 ",
                        "const got = []; const p = chrome.runtime.connect({name: 'p6'});"
                        " p.onMessage.addListener((m) => { got.push(m.back); if (got.length === 2) document.title = "
                        "'cs23 ' + got.join(','); });"
                        " p.postMessage('first'); p.postMessage('second');",
                        title) ||
        title != "cs23 first,second")
        return fail("the worker did not get the messages posted while it woke: " + title);
    if (!f.report("page.port=" + enc("p6 first,second")))
        return fail("a page that was already listening did not get the messages posted while the worker woke");
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

// As in Chromium, opening a port does not keep the worker alive (above), but a message through it, either way, restarts
// the idle timer. The worker's idle timeout is 300 ms here; each run is several times that long.
bool port_messages_restart_the_idle_timer_in_both_directions(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits") ||
        !f.worker_stopped(extension_a) || !f.reload_web_page())
        return false;
    std::string title;
    // To the worker: one message every 100 ms, for a second.
    if (!f.script_title("cs24 ",
                        "const p = chrome.runtime.connect({name: 'p7'}); let n = 0;"
                        " const timer = setInterval(() => { p.postMessage(++n); if (n === 10) { clearInterval(timer); "
                        "document.title = 'cs24 sent'; } }, 100);",
                        title) ||
        title != "cs24 sent" || f.info(extension_a).state != ELARIS_EXTENSION_WORKER_RUNNING)
        return fail("messages to the worker did not keep it running: " + title);
    // From the worker: it posts eight messages over 800 ms after a single one from here.
    if (!f.worker_stopped(extension_a) || !f.reload_web_page())
        return fail("the worker did not stop once the traffic ended");
    if (!f.script_title("cs25 ",
                        "const got = []; const p = chrome.runtime.connect({name: 'p8'});"
                        " p.onMessage.addListener((m) => { got.push(m.back); if (got.length === 8) document.title = "
                        "'cs25 ' + got.length; });"
                        " p.postMessage({ticks: 8});",
                        title) ||
        title != "cs25 8")
        return fail("messages from the worker did not keep it running: " + title);
    if (!f.worker_stopped(extension_a))
        return fail("the worker did not stop once the traffic ended, so the timer was not being tested");
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

// A message past a limit is answered with an error, not left pending.
bool a_message_over_a_limit_is_answered_with_an_error(Fixture& f) {
    std::string title;
    if (!f.reload_web_page() ||
        !f.script_title("cs23 ",
                        "let v = 1; for (let i = 0; i < 300; ++i) v = [v];"
                        " chrome.runtime.sendMessage(v).then(() => { document.title = 'cs23 answered'; },"
                        " (e) => { document.title = 'cs23 ' + e.message; });",
                        title) ||
        !contains(title, "limit"))
        return fail("a message nested past the depth limit was not answered with an error: " + title);
    return true;
}

// ---------------------------------------------------------------------------------------------------------------------
// chrome.storage. The store is the host's, so here it is a stand-in that records what the browser process asked of it
// and answers as the real one would for a write (a change) and for a read, so what is checked is the engine: who may
// call, what the caller is taken to be, and who hears of a change.

struct Store {
    std::vector<std::string> calls;
    std::string answer;
    bool defer_action_popup{false};
    uint64_t deferred_context{0};
    uint64_t deferred_request{0};
} g_store;

uint64_t json_u64(std::string const& text, char const* name) {
    auto key = std::string("\"") + name + "\":";
    auto position = text.find(key);
    if (position == std::string::npos)
        return 0;
    position += key.size();
    uint64_t value = 0;
    auto const* first = text.data() + position;
    auto const* last = text.data() + text.size();
    auto parsed = std::from_chars(first, last, value);
    return parsed.ec == std::errc{} ? value : 0;
}

char const* handle_storage(void* context, char const* extension, char const* request) {
    auto& store = *static_cast<Store*>(context);
    std::string text = request;
    store.calls.push_back(std::string(extension) + " " + text);
    if (contains(text, R"("api":"action")") && contains(text, R"("method":"openPopup")")) {
        store.deferred_context = json_u64(text, "contextId");
        store.deferred_request = json_u64(text, "requestId");
        store.answer =
            store.defer_action_popup ? R"({"ok":{"pending":true}})" : R"({"error":"No popup is configured."})";
        return store.answer.c_str();
    }
    // `chrome.tabs`/`chrome.windows`: the browser owns them, so this answers as it would: a list, or the error a
    // missing tab gives. What the call carried is in `calls`.
    if (contains(text, R"("op":"host")")) {
        store.answer = contains(text, R"("method":"get")")    ? R"({"error":"No tab with id: 99"})"
                       : contains(text, R"("api":"windows")") ? R"({"ok":[{"id":1,"tabs":[]}]})"
                                                              : R"({"ok":[{"id":7,"active":true}]})";
        return store.answer.c_str();
    }
    bool is_set = contains(text, R"("op":"set")");
    // A session area that is closed to content scripts, as `setAccessLevel` leaves it.
    auto access = contains(text, R"("area":"session")") ? "TRUSTED_CONTEXTS" : "TRUSTED_AND_UNTRUSTED_CONTEXTS";
    store.answer = std::string(R"({"ok":)") + (is_set ? "null" : R"({"k":1})") + R"(,"changes":)" +
                   (is_set ? R"({"k":{"newValue":1}})" : "{}") + R"(,"access":")" + access + R"("})";
    return store.answer.c_str();
}

bool a_deferred_action_popup_resolves_only_once_for_its_originating_context(Fixture& f) {
    g_store.defer_action_popup = true;
    g_store.deferred_context = 0;
    g_store.deferred_request = 0;
    auto has_pending_request = [&] { return g_store.deferred_context != 0 && g_store.deferred_request != 0; };

    uint64_t event_id = 0;
    if (!check(elaris_ladybird_extension_runtime_event(f.bridge, extension_a, ELARIS_EXTENSION_RUNTIME_ACTION_CLICKED,
                                                       R"({"id":7,"windowId":11})", &event_id),
               "action click"))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(10), has_pending_request))
        return fail("the service worker's chrome.action.openPopup did not reach the trusted host");
    if (!contains(g_store.calls.back(), R"("trusted":true)") || !contains(g_store.calls.back(), R"("api":"action")") ||
        !contains(g_store.calls.back(), R"("method":"openPopup")"))
        return fail("the service worker's deferred action request did not carry its authenticated context");

    auto context = g_store.deferred_context;
    auto request = g_store.deferred_request;
    settle(f.bridge, std::chrono::milliseconds(100));
    if (f.provider.reports("worker.openPopup=resolved") != 0)
        return fail("the service worker's openPopup Promise resolved before the browser completed it");
    if (!check(elaris_ladybird_extension_host_response(f.bridge, context, request, R"({"ok":null})"),
               "complete worker action popup request") ||
        !f.report("worker.openPopup=resolved"))
        return fail("the service worker did not resolve its Promise after host completion");
    if (elaris_ladybird_extension_host_response(f.bridge, context, request, R"({"ok":null})") == 0)
        return fail("the service worker's deferred action request was completed more than once");

    g_store.deferred_context = 0;
    g_store.deferred_request = 0;
    auto const url = std::string("chrome-extension://") + extension_a + "/action.html";
    if (!f.load(f.ext, extension_view_id, url))
        return fail("the action popup page did not load");
    if (!wait_until(f.bridge, std::chrono::seconds(10), has_pending_request))
        return fail("chrome.action.openPopup did not reach the trusted host");
    if (!contains(g_store.calls.back(), R"("trusted":true)") || !contains(g_store.calls.back(), R"("api":"action")") ||
        !contains(g_store.calls.back(), R"("method":"openPopup")"))
        return fail("the deferred action request did not carry its authenticated API context");

    context = g_store.deferred_context;
    request = g_store.deferred_request;
    if (!check(elaris_ladybird_extension_host_response(f.bridge, context, request, R"({"ok":null})"),
               "complete action popup request") ||
        !wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return f.events.title[extension_view_id] == "action-opened"; }))
        return fail("the deferred openPopup Promise did not resolve after the host completed it");
    if (elaris_ladybird_extension_host_response(f.bridge, context, request, R"({"ok":null})") == 0)
        return fail("the deferred action request was completed more than once");

    // A pending request belongs to a particular document. A late completion after navigation must be refused.
    g_store.deferred_context = 0;
    g_store.deferred_request = 0;
    if (!f.load(f.ext, extension_view_id, url) || !wait_until(f.bridge, std::chrono::seconds(10), has_pending_request))
        return fail("the second action popup request did not reach the host");
    context = g_store.deferred_context;
    request = g_store.deferred_request;
    if (!f.load(f.ext, extension_view_id, std::string("chrome-extension://") + extension_a + "/ext.html"))
        return fail("the action popup context did not navigate away");
    if (elaris_ladybird_extension_host_response(f.bridge, context, request, R"({"ok":null})") == 0)
        return fail("a stale action popup completion survived its originating document");
    g_store.defer_action_popup = false;
    return true;
}

bool a_dedicated_extension_popup_reports_its_bounded_document_size(Fixture& f) {
    if (!check(elaris_ladybird_set_extension_popup_size_reporting(f.ext, 1), "enable popup size reporting") ||
        !check(elaris_ladybird_resize(f.ext, 320, 120, 1), "set popup measurement viewport") ||
        !f.load(f.ext, extension_view_id, std::string("chrome-extension://") + extension_a + "/size.html"))
        return fail("the dedicated extension popup size fixture did not load");
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] {
            auto const found = f.events.popup_sizes.find(extension_view_id);
            return found != f.events.popup_sizes.end() && found->second.first >= 520 && found->second.second >= 280;
        }))
        return fail("the browser-owned popup observer did not report the document's dimensions");
    return check(elaris_ladybird_set_extension_popup_size_reporting(f.ext, 0), "disable popup size reporting");
}

// A content script of the storage extension, run in a fresh page.
bool run_storage_script(Fixture& f, std::string_view script) {
    f.events.title[web_view_id].clear();
    return f.reload_web_page() && f.run_script(extension_c, script, manifest_c, granted_storage);
}

bool storage_exists_only_for_an_extension_granted_it(Fixture& f) {
    std::string title;
    if (!f.reload_web_page())
        return fail("the web page did not load");
    f.events.title[web_view_id].clear();
    if (!f.run_script(extension_a, "document.title = 'sa ' + typeof chrome.storage;") || !f.title("sa ", title) ||
        title != "sa undefined")
        return fail("an extension without the permission has chrome.storage: " + title);
    if (!run_storage_script(f,
                            "document.title = 'sc ' + typeof chrome.storage + ' ' + typeof chrome.storage.local.get + "
                            "' ' + typeof chrome.storage.sync + ' ' + typeof chrome.storage.managed + ' ' + "
                            "typeof chrome.tabs + ' ' + typeof chrome.windows;") ||
        !f.title("sc ", title) || title != "sc object function undefined undefined undefined undefined")
        return fail("an extension with the permission does not have exactly local and session, or a content script "
                    "has the browser's tabs: " +
                    title);
    return true;
}

bool a_content_script_reaches_the_store_as_an_untrusted_context(Fixture& f) {
    std::string title;
    auto before = g_store.calls.size();
    if (!run_storage_script(f,
                            "chrome.storage.local.get('k', (r) => { document.title = 'sg ' + JSON.stringify(r); });") ||
        !f.title("sg ", title) || title != R"(sg {"k":1})")
        return fail("a content script was not answered by the store: " + title);
    if (g_store.calls.size() != before + 1 || !g_store.calls.back().starts_with(std::string(extension_c) + " ") ||
        !contains(g_store.calls.back(), R"("trusted":false)") || !contains(g_store.calls.back(), R"("area":"local")"))
        return fail("the store was not asked for the extension, as an untrusted caller: " + g_store.calls.back());
    return true;
}

bool a_compromised_renderer_cannot_forge_who_it_is_or_whom_it_speaks_for_at_the_store(Fixture& f) {
    std::string title, report;
    if (!run_storage_script(f, "document.title = 'sf up';") || !f.title("sf ", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t mine = 0;
    if (!context_of(report, 0, mine))
        return fail("the renderer has no content-script context: " + report);
    auto calls = [&] { return g_store.calls.size(); };
    auto before = calls();

    // The control: its own context's call goes through, and says what the browser knows it to be, not what it claimed.
    if (!f.probe(f.web, "storage_request", mine, 5000, R"({"area":"session","op":"get","trusted":true})", report) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return calls() > before; }))
        return fail("the owner's own storage request was refused, so the refusals below prove nothing");
    if (!contains(g_store.calls.back(), R"("trusted":false)"))
        return fail("a content script made itself a trusted context: " + g_store.calls.back());
    before = calls();

    if (!f.probe(f.web, "storage_request", 987654321, 5001, R"({"area":"local","op":"get"})", report) ||
        !f.probe(f.ext, "storage_request", mine, 5002, R"({"area":"local","op":"get"})", report) ||
        !f.probe(f.web, "storage_request", mine, 5003, "{", report) ||
        !f.probe(f.web, "storage_request", mine, 5004, std::string(100000, '['), report) ||
        !f.probe(f.web, "storage_request", mine, 5005, "[]", report))
        return false;
    settle(f.bridge, std::chrono::milliseconds(700));
    if (calls() != before)
        return fail("a forged or malformed storage request reached the store: " + g_store.calls.back());
    if (!f.probe(f.web, "storage_request", mine, 5007,
                 R"({"api":"action","method":"openPopup","args":[],"trusted":true,"contextId":1,"requestId":1})",
                 report))
        return false;
    settle(f.bridge, std::chrono::milliseconds(300));
    if (calls() != before)
        return fail("a content script forged a trusted action popup request: " + g_store.calls.back());
    // Nothing a forger did left the browser unable to answer.
    if (!f.probe(f.web, "storage_request", mine, 5006, R"({"area":"local","op":"get"})", report) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return calls() > before; }))
        return fail("the browser did not survive the forged storage requests");
    return true;
}

bool a_change_reaches_the_other_contexts_and_a_closed_area_only_the_trusted_ones(Fixture& f) {
    std::string title;
    // The content script listens, and writes `local`. It hears its own change, as in Chrome, and so does the worker.
    if (!run_storage_script(f, R"(
            globalThis.heard = '';
            chrome.storage.onChanged.addListener((c, a) => { heard += a + JSON.stringify(c) + ';'; document.title = 'ev ' + heard; });
            chrome.storage.local.set({ k: 1 });
        )") ||
        !f.title("ev ", title) || title != R"(ev local{"k":{"newValue":1}};)")
        return fail("a writer did not hear its own change: " + title);
    auto const changed_local = "wc.changed=" + enc(R"(local{"k":{"newValue":1}})");
    if (!f.report(changed_local))
        return fail("the worker did not hear a content script's change");

    // The worker writes `session`, which is closed to content scripts: the worker hears it, the content script does
    // not.
    auto session_heard = f.provider.reports("wc.changed=" + enc(R"(session{"k":{"newValue":1}})"));
    f.events.title[web_view_id] = "";
    // The worker is asked, by a message from the page's own content script, to write the closed area.
    if (!f.run_script(extension_c, "chrome.runtime.sendMessage({ t: 'setsession' });", manifest_c, granted_storage) ||
        !wait_until(f.bridge, std::chrono::seconds(15), [&] {
            return f.provider.reports("wc.changed=" + enc(R"(session{"k":{"newValue":1}})")) > session_heard;
        }))
        return fail("the worker did not hear its own session change");
    settle(f.bridge, std::chrono::milliseconds(700));
    if (f.events.title[web_view_id].starts_with("ev ") && contains(f.events.title[web_view_id], "session"))
        return fail("a content script heard a change to an area closed to it: " + f.events.title[web_view_id]);

    // The control: `local` is open to it, so a write from the worker reaches it.
    if (!f.run_script(extension_c, "chrome.runtime.sendMessage({ t: 'setlocal' });", manifest_c, granted_storage) ||
        !f.title("ev ", title) || !contains(title, "local") || contains(title, "session"))
        return fail("a content script did not hear the worker's change to an open area: " + title);
    return true;
}

bool tabs_and_windows_are_forwarded_to_the_browser_from_the_extensions_own_contexts_only(Fixture& f) {
    auto before = g_store.calls.size();
    if (!f.run_script(extension_c, "chrome.runtime.sendMessage({ t: 'host' });", manifest_c, granted_storage) ||
        !f.report("host.shape=" + enc("function function -1 -1 -2 undefined")) ||
        !f.report("host.query=" + enc(R"([{"id":7,"active":true}])")) ||
        !f.report("host.get=" + enc("rejected No tab with id: 99")) ||
        !f.report("host.windows=" + enc(R"([{"id":1,"tabs":[]}] undefined)")))
        return fail("the worker's tabs and windows calls were not answered as the browser answered them");
    // What reached the browser: a worker is a trusted caller, an omitted optional argument is not an argument, and a
    // trailing `undefined` is dropped.
    auto sent = std::vector<std::string>(g_store.calls.begin() + before, g_store.calls.end());
    auto saw = [&](std::string const& needle) {
        return std::any_of(sent.begin(), sent.end(), [&](auto const& call) { return contains(call, needle); });
    };
    if (!saw(R"("api":"tabs")") || !saw(R"("method":"query")"))
        return fail("the browser was not asked to query tabs");
    if (!saw(R"("args":[{"active":true}])"))
        return fail("the query's arguments were not forwarded");
    if (!saw(R"("trusted":true)") || saw(R"("trusted":false)"))
        return fail("the worker was not a trusted caller of the browser");
    if (!saw(R"("method":"update")") || !saw(R"("args":[7,{"muted":true}])"))
        return fail("an omitted optional argument was forwarded");

    // The control for the refusal: a content script's call reaches the browser too, stamped as untrusted, which is what
    // the browser refuses; the renderer cannot stamp itself otherwise.
    std::string title, report;
    if (!run_storage_script(f, "document.title = 'hc up';") || !f.title("hc ", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t mine = 0;
    if (!context_of(report, 0, mine))
        return fail("the renderer has no content-script context");
    auto calls_before = g_store.calls.size();
    if (!f.probe(f.web, "storage_request", mine, 7000,
                 R"({"op":"host","api":"tabs","method":"query","args":[{}],"trusted":true})", report) ||
        !wait_until(f.bridge, std::chrono::seconds(10), [&] { return g_store.calls.size() > calls_before; }))
        return fail("a content script's host call did not reach the browser to be refused");
    return contains(g_store.calls.back(), R"("trusted":false)") ||
           fail("a content script's host call was not stamped untrusted: " + g_store.calls.back());
}

bool a_change_wakes_a_stopped_worker_that_listened(Fixture& f) {
    ElarisExtensionWorkerLimits limits{300, 300000, 30000, 500, 400, 1600, 10000};
    if (!check(elaris_ladybird_set_extension_worker_limits(f.bridge, &limits), "limits") ||
        !f.worker_stopped(extension_c))
        return fail("the idle storage worker was not stopped");
    auto starts = f.info(extension_c).starts;
    auto heard = f.provider.reports("wc.changed=");
    // The change is a content script's write; nothing messages the worker.
    if (!run_storage_script(f, "chrome.storage.local.set({ k: 1 });") ||
        !wait_until(f.bridge, std::chrono::seconds(20), [&] { return f.provider.reports("wc.changed=") > heard; }))
        return fail("a change did not reach a worker that was asleep");
    if (f.info(extension_c).starts != starts + 1)
        return fail("the change did not start the worker exactly once");
    ElarisExtensionWorkerLimits defaults{30000, 300000, 30000, 500, 400, 1600, 10000};
    return check(elaris_ladybird_set_extension_worker_limits(f.bridge, &defaults), "limits");
}

bool a_context_of_an_older_generation_is_refused_at_the_store(Fixture& f) {
    std::string title, report;
    if (!run_storage_script(f, "document.title = 'sg2 up';") || !f.title("sg2 ", title) ||
        !f.probe(f.web, "diagnostics", 0, 0, "", report))
        return false;
    uint64_t old_context = 0;
    if (!context_of(report, 0, old_context))
        return fail("the renderer has no content-script context");
    auto before = g_store.calls.size();
    if (!check(elaris_ladybird_extension_register(f.bridge, extension_c, 2, manifest_c, 1, granted_storage),
               "register"))
        return false;
    if (!f.probe(f.web, "storage_request", old_context, 6000, R"({"area":"local","op":"get"})", report))
        return false;
    settle(f.bridge, std::chrono::milliseconds(700));
    return g_store.calls.size() == before || fail("a context of an older generation reached the store");
}

bool revoking_stops_the_worker_and_forgets_the_extension(Fixture& f) {
    auto info = f.info(extension_a);
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_a, 5), "revoke"))
        return false;
    if (!wait_until(f.bridge, std::chrono::seconds(10),
                    [&] { return f.info(extension_a).state != ELARIS_EXTENSION_WORKER_RUNNING; }))
        return fail("the worker kept running after the revocation");
    (void)info;
    // Not registered: the browser plans no content-script run and opens no context for it.
    if (!f.reload_web_page())
        return fail("the web page did not load");
    uint64_t ns = 0, local = 0;
    if (!check(elaris_ladybird_view_document_id(f.web, &ns, &local), "document id"))
        return false;
    auto request = std::string(R"({"op":"run","extension":")") + extension_a +
                   R"(","generation":1,"document":{"namespace":)" + std::to_string(ns) + R"(,"local":)" +
                   std::to_string(local) +
                   R"(},"scripts":[{"name":"cs.js","source":"document.title = 'revoked ran'"}]})";
    if (elaris_ladybird_extension_run(f.web, request.c_str()) == 0)
        return fail("a revoked extension was planned a run");
    settle(f.bridge, std::chrono::milliseconds(500));
    return f.events.title[web_view_id] != "revoked ran" || fail("a revoked extension's script ran");
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    setenv("ELARIS_EXTENSION_PROBES", "1", 1);
    if (argc != 3) {
        std::cerr << "usage: elaris_ladybird_extension_messaging RESOURCE_DIR PROFILE_DIR\n";
        return 2;
    }
    auto profile = std::filesystem::absolute(argv[2]);
    std::filesystem::create_directories(profile);

    Server server;
    if (!server.start()) {
        std::cerr << "could not start the loopback server\n";
        return 1;
    }
    Provider provider;
    auto add = [&](char const* extension, char const* path, std::string body, char const* type) {
        provider.files[std::string("chrome-extension://") + extension + "/" + path] = {type, std::move(body)};
    };
    add(extension_a, "worker.js", replace_all(worker_script, "WHO", "worker"), "text/javascript");
    add(extension_b, "worker.js", replace_all(worker_script, "WHO", "workerB"), "text/javascript");
    add(extension_c, "worker.js", storage_worker_script, "text/javascript");
    add(extension_a, "ext.html", page_html, "text/html");
    add(extension_a, "page.js", page_script, "text/javascript");
    add(extension_a, "action.html", action_popup_html, "text/html");
    add(extension_a, "action.js", action_popup_script, "text/javascript");
    add(extension_a, "size.html",
        "<!doctype html><link rel=stylesheet href=size.css><body><div id=content>popup size fixture</div>",
        "text/html");
    add(extension_a, "size.css", "html,body{margin:0}#content{width:520px;height:280px}", "text/css");

    Events events;
    ElarisLadybird* bridge = nullptr;
    if (!check(elaris_ladybird_create(argv[1], profile.c_str(), on_event, &events, &bridge), "initialize") ||
        !check(elaris_ladybird_set_extension_resource_provider(bridge, provide, &provider), "set provider") ||
        !check(elaris_ladybird_set_extension_storage_handler(bridge, handle_storage, &g_store), "set storage handler"))
        return 1;
    ElarisLadybirdView* web = nullptr;
    ElarisLadybirdView* ext = nullptr;
    if (!check(elaris_ladybird_create_view(bridge, web_view_id, &web), "create view") ||
        !check(elaris_ladybird_resize(web, 800, 600, 1), "resize") ||
        !check(elaris_ladybird_create_view(bridge, extension_view_id, &ext), "create view") ||
        !check(elaris_ladybird_resize(ext, 800, 600, 1), "resize"))
        return 1;

    Fixture f{bridge, web, ext, provider, events, server};
    bool passed =
        check(elaris_ladybird_extension_register(bridge, extension_a, 1, manifest_a, 1, nullptr), "register a") &&
        check(elaris_ladybird_extension_register(bridge, extension_b, 1, manifest_b, 1, nullptr), "register b") &&
        check(elaris_ladybird_extension_register(bridge, extension_c, 1, manifest_c, 1, granted_storage),
              "register c") &&
        check(elaris_ladybird_extension_worker_start(
                  bridge, extension_a, 1, (std::string("chrome-extension://") + extension_a + "/worker.js").c_str(), 1),
              "start worker a") &&
        check(elaris_ladybird_extension_worker_start(
                  bridge, extension_b, 1, (std::string("chrome-extension://") + extension_b + "/worker.js").c_str(), 1),
              "start worker b") &&
        check(elaris_ladybird_extension_worker_start(
                  bridge, extension_c, 1, (std::string("chrome-extension://") + extension_c + "/worker.js").c_str(), 1),
              "start worker c") &&
        f.running(extension_a) && f.running(extension_b) && f.running(extension_c) &&
        f.report("wc.started=" + enc("object:function")) && f.report("worker.started=" + enc("object:function")) &&
        f.report("workerB.started=" + enc("object:function")) &&
        a_content_script_has_the_messaging_half_of_runtime_and_nothing_else(f) &&
        get_url_names_dynamic_resources_by_the_dynamic_host_and_nothing_else_by_it(f) &&
        chrome_i18n_answers_as_chromium_does(f) &&
        chrome_i18n_exists_without_an_environment_and_in_the_web_page_not_at_all(f) &&
        the_web_page_itself_has_no_chrome(f) &&
        a_content_script_gets_an_answer_from_the_worker_with_the_senders_identity(f) &&
        promises_async_replies_and_unanswered_messages_behave_as_in_chrome(f) && invalid_calls_fail_as_in_chrome(f) &&
        a_message_for_another_extension_is_refused_and_never_delivered(f) &&
        a_dedicated_extension_popup_reports_its_bounded_document_size(f) &&
        ports_carry_messages_and_tell_the_other_end_when_they_close(f) &&
        an_extension_page_and_the_worker_message_each_other(f) &&
        a_deferred_action_popup_resolves_only_once_for_its_originating_context(f) &&
        lifecycle_events_reach_listeners_once_and_a_wake_is_not_one(f) &&
        browser_events_reach_the_worker_with_chrome_listener_arguments(f) &&
        a_message_wakes_a_stopped_worker_and_a_wake_fires_no_lifecycle_event(f) &&
        a_port_ends_when_its_document_goes_away(f) &&
        a_compromised_renderer_cannot_forge_contexts_ports_or_messages(f) &&
        a_compromised_worker_cannot_forge_contexts_ports_or_messages(f) &&
        a_content_script_cannot_list_contexts_or_reload_the_extension(f) &&
        an_open_port_does_not_keep_the_worker_alive_and_closes_when_it_ends(f) &&
        a_connection_posted_to_while_the_worker_starts_loses_nothing(f) &&
        a_connection_reaches_a_listening_page_while_the_worker_wakes(f) &&
        port_messages_restart_the_idle_timer_in_both_directions(f) &&
        a_message_over_a_limit_is_answered_with_an_error(f) && storage_exists_only_for_an_extension_granted_it(f) &&
        a_content_script_reaches_the_store_as_an_untrusted_context(f) &&
        a_compromised_renderer_cannot_forge_who_it_is_or_whom_it_speaks_for_at_the_store(f) &&
        tabs_and_windows_are_forwarded_to_the_browser_from_the_extensions_own_contexts_only(f) &&
        a_change_reaches_the_other_contexts_and_a_closed_area_only_the_trusted_ones(f) &&
        a_change_wakes_a_stopped_worker_that_listened(f) &&
        a_context_of_an_older_generation_is_refused_at_the_store(f) &&
        revoking_stops_the_worker_and_forgets_the_extension(f);
    elaris_ladybird_destroy(bridge);
    std::cout << (passed ? "extension messaging: all checks passed\n" : "extension messaging: FAILED\n");
    return passed ? 0 : 1;
}
