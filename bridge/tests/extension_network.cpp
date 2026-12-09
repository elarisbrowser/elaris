// Runs extension network access against the real engine: an extension's page and background worker fetch from a local
// HTTP server, and the browser process decides which hosts they may read without that server's consent (CORS).
//
// The server answers on two names for the same loopback interface. `127.0.0.1` is the host extension A is granted;
// `localhost` is not, and is a different origin as far as CORS goes. Routes that carry no CORS headers show what a grant
// is worth: they succeed for the granted host and fail for the other. A route that carries them shows that the ordinary
// rules still apply to hosts that were not granted.
//
// Both contexts run the same battery of fetches and report each result by fetching `/report?key=value` from their own
// package, which the resource provider counts. Requests that must be in flight while the test acts are held by the
// server. A content script of the same extension runs in a website's page and reports through its title.

#include <elaris_ladybird.h>

#include <filesystem>
#include <iostream>

#include "dev_options.h"
#include "extension_test_support.h"

using namespace extension_test;

namespace {

constexpr char const* extension_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
constexpr char const* extension_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
constexpr char const* manifest_a =
    R"({"manifest_version":3,"name":"Net A","version":"1.0","host_permissions":["http://127.0.0.1/*"]})";
constexpr char const* manifest_b = R"({"manifest_version":3,"name":"Net B","version":"1.0"})";
constexpr char const* granted_patterns = R"(["http://127.0.0.1/*"])";
constexpr uint64_t web_view_id = 1;
constexpr uint64_t extension_view_id = 2;

// The battery. `WHO` is the context's name in its reports.
constexpr char const* battery = R"(
const R = (k, v) => fetch('/report?' + encodeURIComponent(k) + '=' + encodeURIComponent(v), { mode: 'no-cors' }).catch(() => {});
const port = new URLSearchParams(location.search).get('port');
const holds = new URLSearchParams(location.search).get('holds') === '1';
const granted = 'http://127.0.0.1:' + port, other = 'http://localhost:' + port;
const text = async (url, init) => {
    try { const r = await fetch(url, init); return r.status + ' ' + await r.text(); } catch (e) { return 'error'; }
};
const name = async (url, init) => { try { await fetch(url, init); return 'ok'; } catch (e) { return e.name; } };

(async () => {
    R('WHO.xhr-type', typeof XMLHttpRequest);
    // A request that is held while the test withdraws the grant, and one held while it revokes the extension.
    const withdrawn = holds ? text(granted + '/hold-grant') : null;
    if (holds) fetch(granted + '/hold-revoke').catch(() => {});

    R('WHO.granted', await text(granted + '/plain'));
    R('WHO.other', await text(other + '/plain'));
    R('WHO.other-cors', await text(other + '/cors'));

    try {
        const post = await fetch(granted + '/echo?x=1', { method: 'POST', headers: { 'X-Test': 'one', 'Content-Type': 'application/json' }, body: JSON.stringify({ a: [1, 2] }) });
        R('WHO.post', JSON.stringify({ status: post.status, type: post.type, custom: post.headers.get('x-custom'), body: await post.json() }));
    } catch (e) { R('WHO.post', 'error'); }

    R('WHO.redirect', await text(granted + '/redirect-granted'));
    R('WHO.redirect-other', await text(granted + '/redirect-other'));
    R('WHO.redirect-other-cors', await text(granted + '/redirect-other-cors'));

    const chunks = []; const times = [];
    try {
        const reader = (await fetch(granted + '/stream')).body.getReader();
        for (;;) { const { done, value } = await reader.read(); if (done) break; chunks.push(new TextDecoder().decode(value)); times.push(Date.now()); }
    } catch (e) { chunks.push('error ' + e.name); }
    R('WHO.stream', chunks.join('|') + ' spread=' + (times.length > 1 && times[times.length - 1] - times[0] >= 300));

    R('WHO.abort', await (async () => { const c = new AbortController(); setTimeout(() => c.abort(), 300); return name(granted + '/hang', { signal: c.signal }); })());
    R('WHO.timeout', await name(granted + '/hang', { signal: AbortSignal.timeout(300) }));

    if (typeof XMLHttpRequest === 'function') {
        const xhr = (url) => new Promise((resolve) => {
            const x = new XMLHttpRequest(); x.open('GET', url);
            x.onload = () => resolve(x.status + ' ' + x.responseText + ' custom=' + x.getResponseHeader('x-custom'));
            x.onerror = () => resolve('error'); x.send();
        });
        R('WHO.xhr', await xhr(granted + '/echo'));
        R('WHO.xhr-other', await xhr(other + '/plain'));
    }
    R('WHO.done', '1');

    if (holds) {
        withdrawn.then((result) => R('WHO.withdrawn', result));
        // What the grant allows right now, as it changes.
        let last = null, count = 0;
        for (;;) {
            const now = await text(granted + '/plain');
            if (now !== last) { last = now; R('WHO.poll' + ++count, now); }
            await new Promise((resolve) => setTimeout(resolve, 100));
        }
    }
})();
)";

std::string route(Request const& request, Server& server) {
    auto const& path = request.path;
    auto json_headers = "Content-Type: text/plain\r\n";
    auto cors = std::string("Access-Control-Allow-Origin: *\r\n");
    if (path.starts_with("/plain"))
        return http("200 OK", "plain", json_headers);
    if (path.starts_with("/cors"))
        return http("200 OK", "cors", json_headers + cors);
    if (path.starts_with("/echo")) {
        auto origin = request.headers.count("origin") ? request.headers.at("origin") : "-";
        auto test = request.headers.count("x-test") ? request.headers.at("x-test") : "-";
        auto body = "{\"method\":\"" + request.method + "\",\"test\":\"" + test + "\",\"origin\":\"" + origin +
                    "\",\"body\":" + (request.body.empty() ? "null" : request.body) + "}";
        return http("200 OK", body, "Content-Type: application/json\r\nX-Custom: exposed\r\n");
    }
    if (path.starts_with("/redirect-granted"))
        return http("302 Found", "", "Location: " + server.url("/plain") + "\r\n");
    if (path.starts_with("/redirect-other-cors"))
        return http("302 Found", "", "Location: " + server.url("/cors", "localhost") + "\r\n");
    if (path.starts_with("/redirect-other"))
        return http("302 Found", "", "Location: " + server.url("/plain", "localhost") + "\r\n");
    if (path.starts_with("/stream"))
        return http_stream({"one", "two", "three"}, json_headers);
    if (path.starts_with("/web"))
        return http("200 OK", "<!doctype html><title>web</title><body>web", "Content-Type: text/html\r\n");
    // Held routes answer once released.
    if (path.starts_with("/hold") || path.starts_with("/hang"))
        return http("200 OK", "late", json_headers);
    return http("404 Not Found", "no route");
}

struct Fixture {
    ElarisLadybird* bridge;
    ElarisLadybirdView* web;
    ElarisLadybirdView* ext;
    Provider& provider;
    Events& events;
    Server& server;
    // The polling contexts report each change in whether the granted host can be read; this is how many they have
    // reported, and what the last was.
    int polls = 0;
    bool readable = false;

    bool report(std::string const& needle, int seconds = 20) {
        return wait_until(bridge, std::chrono::seconds(seconds), [&] { return provider.reports(needle) > 0; }) ||
               fail("no report of " + needle);
    }
    // What `key` reported, as sent (URL-encoded), once it has.
    bool value(std::string const& key, std::string& out, int seconds = 20) {
        if (!wait_until(bridge, std::chrono::seconds(seconds), [&] { return !provider.value_of(key).empty(); }))
            return fail("no report of " + key);
        out = provider.value_of(key);
        return true;
    }
    bool expect(std::string const& key, std::string const& wanted) {
        std::string got;
        if (!value(key, got))
            return false;
        return got == enc(wanted) || fail(key + " was '" + got + "', not '" + enc(wanted) + "'");
    }
    bool load(ElarisLadybirdView* view, uint64_t id, std::string const& url) {
        auto before = events.loads[id];
        return check(elaris_ladybird_load(view, url.c_str()), "load") &&
               wait_until(bridge, std::chrono::seconds(30), [&] { return events.loads[id] > before; });
    }
    std::string start_worker(char const* extension, bool holds) {
        auto url = std::string("chrome-extension://") + extension + "/worker.js?port=" + std::to_string(server.port()) +
                   (holds ? "&holds=1" : "");
        return check(elaris_ladybird_extension_worker_start(bridge, extension, 1, url.c_str(), 0), "start worker")
                   ? ""
                   : "could not start the worker";
    }
    bool load_page(char const* extension, bool holds) {
        return load(ext, extension_view_id,
                    std::string("chrome-extension://") + extension + "/ext.html?port=" + std::to_string(server.port()) +
                        (holds ? "&holds=1" : ""));
    }
    bool set_access(char const* extension, char const* patterns) {
        return check(elaris_ladybird_extension_set_host_access(bridge, extension, 1, patterns), "set host access");
    }
    // Sets extension A's grant and checks that both contexts then find 127.0.0.1 readable, or not: each reports a change
    // of state, so no change must mean no report.
    bool access(char const* patterns, bool now_readable) {
        if (!set_access(extension_a, patterns))
            return false;
        auto next = std::to_string(polls + 1);
        if (now_readable == readable) {
            settle(bridge, std::chrono::milliseconds(700));
            return (provider.reports("page.poll" + next + "=") == 0 && provider.reports("worker.poll" + next + "=") == 0) ||
                   fail(std::string(patterns) + " changed what the extension can read");
        }
        ++polls;
        readable = now_readable;
        auto wanted = now_readable ? enc("200 plain") : std::string("error");
        return (report("page.poll" + next + "=" + wanted) && report("worker.poll" + next + "=" + wanted)) ||
               fail(std::string(patterns) + (now_readable ? " did not grant the host" : " did not withdraw the host"));
    }
    // Runs a content script of extension A in the website the web view shows, and returns the title it sets.
    bool content_script(std::string const& tag, std::string const& script, std::string& out) {
        uint64_t ns = 0, local = 0;
        events.title[web_view_id].clear();
        if (!check(elaris_ladybird_view_document_id(web, &ns, &local), "document id"))
            return false;
        std::string escaped;
        for (char c : script) {
            if (c == '"' || c == '\\')
                escaped += '\\';
            escaped += c == '\n' ? ' ' : c;
        }
        auto request = std::string(R"({"op":"run","extension":")") + extension_a +
                       R"(","generation":1,"document":{"namespace":)" + std::to_string(ns) + R"(,"local":)" +
                       std::to_string(local) + R"(},"scripts":[{"name":"cs.js","source":")" + escaped + R"("}]})";
        if (!check(elaris_ladybird_extension_run(web, request.c_str()), "run"))
            return false;
        if (!wait_until(bridge, std::chrono::seconds(15), [&] { return events.title[web_view_id].starts_with(tag); }))
            return fail("the content script did not report " + tag + "; title was '" + events.title[web_view_id] + "'");
        out = events.title[web_view_id];
        return true;
    }
};

bool a_granted_host_is_read_without_cors_and_the_rest_keeps_the_ordinary_rules(Fixture& f) {
    bool ok = true;
    for (auto who : {"page", "worker"}) {
        auto w = std::string(who) + ".";
        if (!f.report(w + "done=1"))
            return false;
        // A granted host needs no CORS headers, and the other name for the same machine does.
        ok &= f.expect(w + "granted", "200 plain");
        ok &= f.expect(w + "other", "error");
        ok &= f.expect(w + "other-cors", "200 cors");
        // Headers and a body go out, and everything comes back, including a header CORS would have hidden.
        ok &= f.expect(w + "post",
                       R"({"status":200,"type":"basic","custom":"exposed","body":{"method":"POST","test":"one","origin":"chrome-extension://)" +
                           std::string(extension_a) + R"(","body":{"a":[1,2]}}})");
        // The grant is asked again at every redirect.
        ok &= f.expect(w + "redirect", "200 plain");
        ok &= f.expect(w + "redirect-other", "error");
        ok &= f.expect(w + "redirect-other-cors", "200 cors");
        // The response arrives in pieces, as the server sent it.
        ok &= f.expect(w + "stream", "one|two|three spread=true");
        // Cancelling and timing out are an AbortError and a TimeoutError, and the request is dropped.
        ok &= f.expect(w + "abort", "AbortError");
        ok &= f.expect(w + "timeout", "TimeoutError");
    }
    // XMLHttpRequest is a page's; a service worker does not have one.
    ok &= f.expect("page.xhr-type", "function");
    ok &= f.expect("worker.xhr-type", "undefined");
    // The Origin header goes with a granted request too (Chrome sends none on a GET to a granted host).
    ok &= f.expect("page.xhr", "200 " +
                                    std::string(R"({"method":"GET","test":"-","origin":"chrome-extension://)") +
                                    extension_a + R"(","body":null} custom=exposed)");
    ok &= f.expect("page.xhr-other", "error");
    if (!ok)
        return false;
    // Each cancelled request (an abort and a timeout, in each context) was a connection the server saw closed, not one
    // that was merely ignored.
    return wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.server.abandoned() >= 4; }) ||
           fail("the server saw " + std::to_string(f.server.abandoned()) + " abandoned requests, not 4");
}

bool a_content_script_stays_under_its_pages_rules(Fixture& f) {
    if (!f.load(f.web, web_view_id, f.server.url("/web", "localhost")))
        return fail("the website did not load");
    std::string title;
    // The extension is granted 127.0.0.1, and the page is on localhost: its script's requests are the page's, so the
    // grant does nothing for them. With the CORS headers, the ordinary rules let it through.
    auto script = std::string("(async () => { const t = async (u) => { try { const r = await fetch(u); return r.status; } "
                              "catch (e) { return 'error'; } }; document.title = 'cs1 ' + await t('") +
                  f.server.url("/plain") + "') + ' ' + await t('" + f.server.url("/cors") + "'); })();";
    if (!f.content_script("cs1 ", script, title) || title != "cs1 error 200")
        return fail("a content script was exempt from CORS for a host its extension was granted: " + title);
    return true;
}

bool an_extension_without_a_grant_gets_the_ordinary_rules(Fixture& f) {
    if (!f.start_worker(extension_b, false).empty())
        return false;
    if (!f.report("workerB.done=1"))
        return false;
    // Extension B is not granted what A is, and nothing A holds is B's.
    return f.expect("workerB.granted", "error") && f.expect("workerB.post", "error") &&
           f.expect("workerB.other-cors", "200 cors") && f.expect("workerB.redirect", "error");
}

bool withdrawing_a_grant_fails_what_is_in_flight_and_granting_again_restores_it(Fixture& f) {
    // The worker and the page each hold a request for the granted host, which the server has read and not answered.
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.server.count("/hold-grant") >= 2; }))
        return fail("the held requests did not arrive");
    // Both contexts are polling; the host is readable.
    f.polls = 1;
    f.readable = true;
    if (!f.report("page.poll1=" + enc("200 plain")) || !f.report("worker.poll1=" + enc("200 plain")))
        return false;
    if (!f.access("[]", false))
        return false;
    f.server.release("/hold-grant");
    // The answer to the held request arrives after the grant was withdrawn, and is not delivered.
    if (!f.expect("page.withdrawn", "error") || !f.expect("worker.withdrawn", "error"))
        return false;
    return f.access(granted_patterns, true);
}

bool the_browser_refuses_a_grant_it_did_not_make_or_cannot_stand_behind(Fixture& f) {
    // An extension that was never registered, a generation the extension is not at, and a list that is not one.
    bool refused = elaris_ladybird_extension_set_host_access(f.bridge, "cccccccccccccccccccccccccccccccc", 1,
                                                             granted_patterns) != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 7, "[\"<all_urls>\"]") != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 0, "[\"<all_urls>\"]") != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, "{\"a\":1}") != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, "[1]") != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, "not json") != 0;
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, "not-an-id", 1, granted_patterns) != 0;
    std::string huge = "[\"http://a.test/" + std::string(3000, 'x') + "\"]";
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, huge.c_str()) != 0;
    std::string many = "[";
    for (int i = 0; i < 4100; ++i)
        many += std::string(i ? "," : "") + "\"http://h" + std::to_string(i) + ".test/*\"";
    many += "]";
    refused &= elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, many.c_str()) != 0;
    if (!refused)
        return fail("a grant the browser could not stand behind was accepted");
    // None of that changed what the extension holds: its host is still readable, and nothing reported a change.
    settle(f.bridge, std::chrono::milliseconds(700));
    return f.provider.reports("page.poll" + std::to_string(f.polls + 1) + "=") == 0 ||
           fail("a refused grant changed the extension's access");
}

bool a_malformed_pattern_grants_nothing(Fixture& f) {
    // Patterns that are not match patterns are dropped one by one, and never widen what the others grant.
    return f.access(R"(["not a pattern","ftp://127.0.0.1/*","http://*foo/*","http://127.0.0.1","http://127.0.0.1:x/*"])",
                    false);
}

// Chrome's match patterns, by scheme, host, port and path, and the other name for the same machine.
bool match_patterns_grant_what_they_say(Fixture& f) {
    return f.access(R"(["http://127.0.0.1/*"])", true) && f.access(R"(["https://127.0.0.1/*"])", false) &&
           f.access(R"(["*://127.0.0.1/*"])", true) && f.access(R"(["http://127.0.0.1:1/*"])", false) &&
           f.access(R"(["http://127.0.0.1/pla*"])", true) && f.access(R"(["http://127.0.0.1/other/*"])", false) &&
           f.access(R"(["<all_urls>"])", true) && f.access(R"(["http://LOCALHOST/*"])", false) &&
           f.access(R"(["http://*.localhost/*","http://127.0.0.2/*"])", false) &&
           f.access(R"(["http://127.0.0.1/plain?*"])", false) && f.access(granted_patterns, true);
}

bool revoking_the_extension_cancels_what_is_in_flight_and_nothing_starts_again(Fixture& f) {
    auto abandoned = f.server.abandoned();
    // Each context made one request for /hold-revoke at the start, and the server has held it since.
    if (!wait_until(f.bridge, std::chrono::seconds(10), [&] { return f.server.count("/hold-revoke") >= 2; }))
        return fail("the requests that were to be cancelled never arrived");
    if (!check(elaris_ladybird_extension_revoke(f.bridge, extension_a, 2), "revoke"))
        return false;
    // Both the page's process and the worker's were killed, which closes their connections to the network.
    if (!wait_until(f.bridge, std::chrono::seconds(15), [&] { return f.server.abandoned() >= abandoned + 2; }))
        return fail("revoking the extension did not cancel its requests (" +
                    std::to_string(f.server.abandoned() - abandoned) + " of 2)");
    // Nothing starts again under the revoked generation, and a grant for it is refused.
    if (elaris_ladybird_extension_worker_start(f.bridge, extension_a, 1,
                                               (std::string("chrome-extension://") + extension_a + "/worker.js").c_str(),
                                               0) == 0)
        return fail("a worker started under a revoked generation");
    if (elaris_ladybird_extension_set_host_access(f.bridge, extension_a, 1, granted_patterns) == 0)
        return fail("a grant was accepted for a revoked extension");
    return true;
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    if (argc != 3) {
        std::cerr << "usage: elaris_ladybird_extension_network RESOURCE_DIR PROFILE_DIR\n";
        return 2;
    }
    auto profile = std::filesystem::absolute(argv[2]);
    std::filesystem::create_directories(profile);

    Server server;
    if (!server.start([&](Request const& request) { return route(request, server); })) {
        std::cerr << "could not start the loopback server\n";
        return 1;
    }
    server.hold("/hold-grant");
    server.hold("/hold-revoke");
    server.hold("/hang");
    // Released after the battery has made its requests, in the order the test wants.
    Provider provider;
    for (auto const* extension : {extension_a, extension_b}) {
        provider.add(extension, "worker.js", replace_all(battery, "WHO", extension == extension_a ? "worker" : "workerB"),
                     "text/javascript");
        provider.add(extension, "page.js", replace_all(battery, "WHO", "page"), "text/javascript");
        provider.add(extension, "ext.html", "<!doctype html><title>x</title><script src=\"page.js\"></script>",
                     "text/html");
    }

    Events events;
    ElarisLadybird* bridge = nullptr;
    if (!check(elaris_ladybird_create(argv[1], profile.c_str(), on_event, &events, &bridge), "initialize") ||
        !check(elaris_ladybird_set_extension_resource_provider(bridge, provide, &provider), "set provider"))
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
        check(elaris_ladybird_extension_register(bridge, extension_a, 1, manifest_a, 1), "register a") &&
        check(elaris_ladybird_extension_register(bridge, extension_b, 1, manifest_b, 1), "register b") &&
        f.set_access(extension_a, granted_patterns) && f.start_worker(extension_a, true).empty() &&
        f.load_page(extension_a, true) &&
        a_granted_host_is_read_without_cors_and_the_rest_keeps_the_ordinary_rules(f) &&
        a_content_script_stays_under_its_pages_rules(f) && an_extension_without_a_grant_gets_the_ordinary_rules(f) &&
        withdrawing_a_grant_fails_what_is_in_flight_and_granting_again_restores_it(f) &&
        the_browser_refuses_a_grant_it_did_not_make_or_cannot_stand_behind(f) &&
        a_malformed_pattern_grants_nothing(f) && match_patterns_grant_what_they_say(f) &&
        revoking_the_extension_cancels_what_is_in_flight_and_nothing_starts_again(f);
    elaris_ladybird_destroy(bridge);
    std::cout << (passed ? "extension network: all checks passed\n" : "extension network: FAILED\n");
    return passed ? 0 : 1;
}
