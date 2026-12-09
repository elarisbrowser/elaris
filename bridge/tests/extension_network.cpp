// Probe: what does an extension page and worker get from the network today?
#include <elaris_ladybird.h>
#include <filesystem>
#include "dev_options.h"
#include "extension_test_support.h"
using namespace extension_test;

namespace {
constexpr char const* ext = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
constexpr char const* manifest = R"({"manifest_version":3,"name":"Net","version":"1.0","host_permissions":["http://127.0.0.1/*"]})";
constexpr char const* common = R"(
const R = (k, v) => fetch('/report?' + encodeURIComponent(k) + '=' + encodeURIComponent(v), { mode: 'no-cors' }).catch(() => {});
const port = new URLSearchParams(location.search).get('port');
fetch('http://127.0.0.1:' + port + '/hello').then(async (r) => R('WHO.fetch', r.status + ' ' + await r.text())).catch((e) => R('WHO.fetch', 'error ' + e.message));
)";
}

int main(int, char** argv) {
    apply_dev_options_from_environment();
    auto profile = std::filesystem::absolute(argv[2]);
    std::filesystem::create_directories(profile);
    Server server;
    if (!server.start([&](Request const& r) { std::cerr << "server: " << r.method << " " << r.path << " origin=" << (r.headers.count("origin") ? r.headers.at("origin") : "-") << " ua=" << (r.headers.count("user-agent") ? "y" : "n") << '\n'; return http("200 OK", "hello-from-server", "Content-Type: text/plain\r\nAccess-Control-Allow-Origin: *\r\n"); }))
        return 1;
    Provider provider;
    provider.add(ext, "worker.js", replace_all(common, "WHO", "worker"), "text/javascript");
    provider.add(ext, "page.js", replace_all(common, "WHO", "page"), "text/javascript");
    provider.add(ext, "ext.html", "<!doctype html><title>x</title><script src=\"page.js\"></script>", "text/html");
    Events events;
    ElarisLadybird* bridge = nullptr;
    if (!check(elaris_ladybird_create(argv[1], profile.c_str(), on_event, &events, &bridge), "init") ||
        !check(elaris_ladybird_set_extension_resource_provider(bridge, provide, &provider), "provider"))
        return 1;
    ElarisLadybirdView* view = nullptr;
    check(elaris_ladybird_create_view(bridge, 2, &view), "view");
    check(elaris_ladybird_resize(view, 800, 600, 1), "resize");
    check(elaris_ladybird_extension_register(bridge, ext, 1, manifest, 1), "register");
    auto port = std::to_string(server.port());
    check(elaris_ladybird_extension_worker_start(bridge, ext, 1, (std::string("chrome-extension://") + ext + "/worker.js?port=" + port).c_str(), 0), "worker");
    check(elaris_ladybird_load(view, (std::string("chrome-extension://") + ext + "/ext.html?port=" + port).c_str()), "load");
    settle(bridge, std::chrono::seconds(8));
    for (auto const& r : provider.reports_seen) std::cerr << "report: " << r << '\n';
    std::cerr << "server saw " << server.count("/") << " requests\n";
    elaris_ladybird_destroy(bridge);
}
