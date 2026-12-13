// Checks engine behaviours that Elaris relies on: the bundled site compatibility rules load and override the user agent
// for the sites they name, a PDF opens in Ladybird's pdf.js viewer instead of downloading, and enabling content
// blocking starts a filter-list download even when background updates are disabled, custom
// filters and imported lists reach Ladybird's content blocker, private filters reach only private views and are never
// saved, and the element picker names the element under a point without the page noticing.

#include <elaris_ladybird.h>

#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>

#include <LibURL/Parser.h>
#include <LibWebCommon/Loader/SiteCompatibility.h>
#include <LibWebCommon/Loader/UserAgent.h>
#include <LibWebView/Application.h>
#include <LibWebView/Settings.h>
#include <LibWebView/ViewImplementation.h>

#include <chrono>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <map>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "dev_options.h"
#include "http_fixture.h"

namespace {

struct Events {
    std::string title;
    bool saw_viewer_title = false;
    bool downloaded = false;
    std::map<uint64_t, std::string> titles;
    std::map<uint64_t, int64_t> picks;
    std::map<uint64_t, std::string> elements;
};

void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    if (event->kind == ELARIS_LADYBIRD_DOWNLOAD)
        events.downloaded = true;
    if (event->kind == ELARIS_LADYBIRD_ELEMENT_PICKED)
        events.picks[event->request_id] = std::stoll(event->text);
    if (event->kind == ELARIS_LADYBIRD_ELEMENTS)
        events.elements[event->request_id] = event->text ? event->text : "";
    if (event->kind != ELARIS_LADYBIRD_TITLE)
        return;
    events.title = event->text ? event->text : "";
    events.titles[event->view_id] = events.title;
    events.saw_viewer_title = events.saw_viewer_title || events.title == "PDF.js viewer";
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
        if (std::chrono::steady_clock::now() >= deadline || !check(elaris_ladybird_pump(bridge), "pump"))
            return false;
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return true;
}

void settle(ElarisLadybird* bridge, std::chrono::milliseconds duration) {
    wait_until(bridge, duration, [] { return false; });
}

// Applies the bundled rules to a page origin, the way a fetch from that page does.
bool user_agent_for(WebView::Application const& application, char const* page, String& user_agent) {
    auto url = URL::Parser::basic_parse(StringView(page, strlen(page)));
    if (!url.has_value())
        return false;
    auto data = Web::SiteCompatibilityData::from_json(application.site_compatibility_data());
    if (data.is_error())
        return false;
    auto origin = url->origin();
    user_agent = data.value().user_agent_for(origin, origin, Web::default_user_agent);
    return true;
}

bool site_compatibility_loads() {
    auto const& application = WebView::Application::the();
    String cnn_user_agent;
    String example_user_agent;
    if (!application.site_compatibility_data().is_array() ||
        application.site_compatibility_data().as_array().is_empty()) {
        std::cerr << "the bundled site compatibility data did not load\n";
        return false;
    }
    if (!user_agent_for(application, "https://cnn.com/", cnn_user_agent) ||
        !user_agent_for(application, "https://example.com/", example_user_agent)) {
        std::cerr << "could not apply the site compatibility data\n";
        return false;
    }
    if (cnn_user_agent.bytes_as_string_view().contains("Ladybird"sv)) {
        std::cerr << "cnn.com should hide Ladybird from its user agent\n";
        return false;
    }
    if (!example_user_agent.bytes_as_string_view().contains("Ladybird"sv)) {
        std::cerr << "example.com should keep Ladybird in its user agent\n";
        return false;
    }
    return true;
}

bool pdf_opens_in_viewer(ElarisLadybird* bridge, Events& events, std::string const& url) {
    ElarisLadybirdView* view = nullptr;
    if (!check(elaris_ladybird_create_view(bridge, 1, &view), "create view") ||
        !check(elaris_ladybird_resize(view, 800, 600, 1), "resize view") ||
        !check(elaris_ladybird_load(view, url.c_str()), "load PDF"))
        return false;

    wait_until(bridge, std::chrono::seconds(30),
               [&] { return events.saw_viewer_title && events.title == "sample.pdf"; });
    elaris_ladybird_destroy_view(view);

    if (events.downloaded) {
        std::cerr << "the PDF downloaded instead of opening in the viewer\n";
        return false;
    }
    if (!events.saw_viewer_title || events.title != "sample.pdf") {
        std::cerr << "the PDF viewer did not open the document; last title '" << events.title << "'\n";
        return false;
    }
    return true;
}

// Turns the content blocker on with two built-in lists, checks that missing lists start downloading, then turns it off
// and reads the engine's settings back each time.
bool content_blocker_settings_apply(ElarisLadybird* bridge) {
    auto& settings = WebView::Application::settings();
    auto lists_need_download =
        !WebView::Application::the().content_blocker_list_last_updated_at("easyList"sv).has_value() ||
        !WebView::Application::the().content_blocker_list_last_updated_at("easyPrivacy"sv).has_value();
    auto enabled_list = [&](StringView identifier) {
        auto list = settings.content_blocker_list(identifier);
        return list.has_value() && list.value().enabled;
    };
    if (!check(elaris_ladybird_set_content_blocking(bridge, 1, R"(["easyList","easyPrivacy"])"),
               "enable content blocking"))
        return false;
    if (!settings.content_blocker_enabled() || !enabled_list("easyList"sv) || !enabled_list("easyPrivacy"sv) ||
        enabled_list("fanboySocial"sv)) {
        std::cerr << "the engine did not apply the enabled content blocker lists\n";
        return false;
    }
    if (lists_need_download && !WebView::Application::the().content_blocker_list_update_in_progress()) {
        std::cerr << "enabling content blocking did not start downloading missing filter lists\n";
        return false;
    }
    if (elaris_ladybird_set_content_blocking(bridge, 1, "{") == 0) {
        std::cerr << "malformed content blocker lists unexpectedly succeeded\n";
        return false;
    }
    if (!check(elaris_ladybird_set_content_blocking(bridge, 0, "[]"), "disable content blocking"))
        return false;
    if (settings.content_blocker_enabled() || enabled_list("easyList"sv)) {
        std::cerr << "disabling content blocking did not reach the engine\n";
        return false;
    }
    return true;
}

bool custom_content_blocker_filters_apply(ElarisLadybird* bridge) {
    auto& settings = WebView::Application::settings();
    if (!check(elaris_ladybird_set_custom_content_blocker_filters(bridge, "||ads.example^"),
               "set custom content blocker filters"))
        return false;
    if (settings.custom_content_blocker_filters() != "||ads.example^"sv) {
        std::cerr << "the engine did not apply the custom filters\n";
        return false;
    }
    if (!check(elaris_ladybird_import_content_blocker_list(bridge, "Elaris test list", "||local-ads.example^"),
               "import local content blocker list"))
        return false;
    String imported_identifier;
    for (auto const& list : settings.content_blocker_lists())
        if (!list.built_in && list.name == "Elaris test list"sv)
            imported_identifier = list.identifier;
    if (imported_identifier.is_empty()) {
        std::cerr << "the local filter list was not added to Ladybird's settings\n";
        return false;
    }
    char* list_json = nullptr;
    if (!check(elaris_ladybird_content_blocker_lists(bridge, &list_json), "read custom content blocker lists"))
        return false;
    bool listed = list_json && std::string(list_json).find("Elaris test list") != std::string::npos;
    elaris_ladybird_free_string(list_json);
    if (!listed) {
        std::cerr << "the imported list was not visible to Elaris\n";
        return false;
    }
    if (!check(elaris_ladybird_set_content_blocking(bridge, 1, R"(["easyList","easyPrivacy"])"),
               "enable content blocking with the imported list"))
        return false;
    auto imported = settings.content_blocker_list(imported_identifier);
    if (!imported.has_value() || !imported->enabled) {
        std::cerr << "enabling built-in filters disabled the imported list\n";
        return false;
    }
    if (!check(elaris_ladybird_set_content_blocking(bridge, 0, "[]"), "disable content blocking with imported list"))
        return false;
    imported = settings.content_blocker_list(imported_identifier);
    if (!imported.has_value() || !imported->enabled) {
        std::cerr << "disabling content blocking disabled the imported list\n";
        return false;
    }
    if (!check(elaris_ladybird_remove_content_blocker_list(bridge, imported_identifier.to_byte_string().characters()),
               "remove local content blocker list"))
        return false;
    if (settings.content_blocker_list(imported_identifier).has_value()) {
        std::cerr << "the imported list remained in Ladybird settings after removal\n";
        return false;
    }
    return true;
}

// Its title lists the boxes that are hidden.
constexpr char const* filtered_page = R"(<!doctype html><title>loading</title>
<div class=custom>c</div><div class=imported>i</div><div class=private>p</div><div class=later>l</div>
<script>
setInterval(() => {
    const hidden = [...document.querySelectorAll('div')].filter((e) => getComputedStyle(e).display === 'none');
    document.title = 'hidden:' + hidden.map((e) => e.className).join(',');
}, 20);
</script>)";

// A still page. Only drawing it again reports the box's new size, so nothing here makes a hidden box disappear.
constexpr char const* still_page = R"(<!doctype html><title>loading</title>
<div class=still style="height:50px">s</div>
<script>
new ResizeObserver(([entry]) => {
    document.title = 'height:' + entry.contentRect.height;
}).observe(document.querySelector('div'));
</script>)";

// The picker test's page. Its title counts the pointer events it was sent.
constexpr char const* picker_page = R"(<!doctype html><title>events:0</title>
<style>body { margin: 0 } body > * { display: block; box-sizing: border-box; width: 400px; height: 100px; border: 0 }</style>
<section id=plain class="one two" data-secret=x><b style="display:block;height:100px">text</b></section>
<div id=host></div>
<iframe id=frame srcdoc="<body style='margin:0'><p id=inner style='margin:0;height:100px'>frame</p>"></iframe>
<svg id=drawing></svg>
<script>
host.attachShadow({ mode: 'closed' }).innerHTML = '<i id=shadowed style="display:block;height:100px">shadow</i>';
let events = 0;
for (const type of ['mousemove', 'mousedown', 'mouseup', 'click', 'mouseover', 'pointermove', 'pointerdown'])
    addEventListener(type, () => { document.title = 'events:' + ++events; }, true);
</script>)";

// Names in XHTML keep their case, so the second `div` is the last element.
constexpr char const* xhtml_page = R"(<html xmlns="http://www.w3.org/1999/xhtml"><head><title>loading</title>
<style>body { margin: 0 } body > * { display: block; height: 100px }</style></head>
<body><DIV id="upper">1</DIV><div id="first">2</div><div id="second">3</div>
<script>
new ResizeObserver(() => {
    document.title = 'hidden:' + [...document.querySelectorAll('[id]')].filter(it => !it.offsetHeight).map(it => it.id);
}).observe(document.body);
</script></body></html>)";

bool title_becomes(ElarisLadybird* bridge, Events& events, uint64_t view, std::string const& title, char const* when) {
    if (wait_until(bridge, std::chrono::seconds(30), [&] { return events.titles[view] == title; }))
        return true;
    std::cerr << when << ": view " << view << " should say '" << title << "' but says '" << events.titles[view]
              << "'\n";
    return false;
}

bool open(ElarisLadybird* bridge, uint64_t id, bool is_private, std::string const& url, ElarisLadybirdView*& view) {
    auto created = is_private ? elaris_ladybird_create_private_view(bridge, id, &view)
                              : elaris_ladybird_create_view(bridge, id, &view);
    return check(created, "create view") && check(elaris_ladybird_resize(view, 800, 600, 1), "resize view") &&
           check(elaris_ladybird_load(view, url.c_str()), "load page");
}

bool profile_mentions(std::string const& profile, std::string const& text) {
    for (auto const& entry : std::filesystem::recursive_directory_iterator(profile)) {
        if (!entry.is_regular_file())
            continue;
        std::ifstream file(entry.path(), std::ios::binary);
        std::string content{std::istreambuf_iterator<char>(file), {}};
        if (content.find(text) != std::string::npos)
            return true;
    }
    return false;
}

bool still_pages_show_filter_changes(ElarisLadybird* bridge, Events& events, bridge_test::HttpFixture const& server) {
    constexpr auto rule = "127.0.0.1##.still";
    if (!check(elaris_ladybird_set_content_blocking(bridge, 1, "[]"), "enable content blocking"))
        return false;
    for (bool is_private : {false, true}) {
        auto set_filters = is_private ? elaris_ladybird_set_private_content_blocker_filters
                                      : elaris_ladybird_set_custom_content_blocker_filters;
        uint64_t id = is_private ? 31 : 30;
        ElarisLadybirdView* view = nullptr;
        if (!open(bridge, id, is_private, server.url("/still"), view) ||
            !title_becomes(bridge, events, id, "height:50", "before a filter"))
            return false;
        settle(bridge, std::chrono::milliseconds(500));
        if (!check(set_filters(bridge, rule), "add a filter") ||
            !title_becomes(bridge, events, id, "height:0", "a still page with a filter"))
            return false;
        settle(bridge, std::chrono::milliseconds(500));
        if (!check(set_filters(bridge, ""), "remove the filter") ||
            !title_becomes(bridge, events, id, "height:50", "a still page without the filter"))
            return false;
        elaris_ladybird_destroy_view(view);
    }
    return check(elaris_ladybird_reset_private_session(bridge), "reset private session") &&
           check(elaris_ladybird_set_content_blocking(bridge, 0, "[]"), "disable content blocking");
}

bool private_filters_stay_private(ElarisLadybird* bridge, Events& events, bridge_test::HttpFixture const& server,
                                  std::string const& profile) {
    constexpr auto custom = "127.0.0.1,localhost##.custom";
    constexpr auto private_rule = "127.0.0.1##.private\nlocalhost##.private";
    if (!check(elaris_ladybird_set_custom_content_blocker_filters(bridge, custom), "set custom filters") ||
        !check(
            elaris_ladybird_import_content_blocker_list(bridge, "Private test list", "127.0.0.1,localhost##.imported"),
            "import list") ||
        !check(elaris_ladybird_set_content_blocking(bridge, 1, "[]"), "enable content blocking"))
        return false;

    ElarisLadybirdView* regular = nullptr;
    ElarisLadybirdView* first = nullptr;
    ElarisLadybirdView* second = nullptr;
    auto filtered = server.url("/filtered");
    if (!open(bridge, 10, false, filtered, regular) || !open(bridge, 11, true, filtered, first) ||
        !title_becomes(bridge, events, 10, "hidden:custom,imported", "before private filters") ||
        !title_becomes(bridge, events, 11, "hidden:custom,imported", "before private filters"))
        return false;

    if (!check(elaris_ladybird_set_private_content_blocker_filters(bridge, private_rule), "set private filters") ||
        !title_becomes(bridge, events, 11, "hidden:custom,imported,private", "with a private filter"))
        return false;
    settle(bridge, std::chrono::milliseconds(300));
    if (!title_becomes(bridge, events, 10, "hidden:custom,imported", "a regular view with a private filter"))
        return false;
    if (WebView::Application::settings().custom_content_blocker_filters() != StringView{custom, strlen(custom)} ||
        profile_mentions(profile, "##.private")) {
        std::cerr << "a private filter was saved\n";
        return false;
    }

    // Ladybird sends every process the usual rules again when a filter changes.
    auto more = std::string(custom) + "\n127.0.0.1,localhost##.later";
    if (!check(elaris_ladybird_set_custom_content_blocker_filters(bridge, more.c_str()), "change custom filters") ||
        !title_becomes(bridge, events, 10, "hidden:custom,imported,later", "after a filter change") ||
        !title_becomes(bridge, events, 11, "hidden:custom,imported,private,later", "after a filter change"))
        return false;

    // Another site gets another process.
    if (!open(bridge, 12, true, server.url("/filtered", "localhost"), second) ||
        !title_becomes(bridge, events, 12, "hidden:custom,imported,private,later", "in a new private process"))
        return false;

    // A list that can't be read must fail the change and leave the blocking in place.
    auto paths = WebView::Application::browser_options().content_blocker_list_paths;
    if (paths.is_empty()) {
        std::cerr << "the imported list has no file\n";
        return false;
    }
    std::filesystem::path list{paths.first().characters()};
    auto moved = list;
    moved += ".moved";
    std::filesystem::rename(list, moved);
    auto result = elaris_ladybird_set_private_content_blocker_filters(bridge, "127.0.0.1##.other");
    std::filesystem::rename(moved, list);
    if (result == 0) {
        std::cerr << "private filters were set without a list that could not be read\n";
        return false;
    }
    settle(bridge, std::chrono::milliseconds(300));
    if (!title_becomes(bridge, events, 11, "hidden:custom,imported,private,later", "after a failed change"))
        return false;

    if (!check(elaris_ladybird_set_private_content_blocker_filters(bridge, ""), "remove private filters") ||
        !title_becomes(bridge, events, 11, "hidden:custom,imported,later", "without private filters") ||
        !check(elaris_ladybird_set_private_content_blocker_filters(bridge, private_rule),
               "set private filters again") ||
        !title_becomes(bridge, events, 11, "hidden:custom,imported,private,later", "with private filters again"))
        return false;

    // A private view that outlives the session stops the rest of the reset, but doesn't keep the filters.
    elaris_ladybird_destroy_view(second);
    if (elaris_ladybird_reset_private_session(bridge) == 0) {
        std::cerr << "the private session was reset with a view open\n";
        return false;
    }
    if (!title_becomes(bridge, events, 11, "hidden:custom,imported,later", "in a view that outlived its session") ||
        !open(bridge, 14, true, server.url("/filtered", "localhost"), second) ||
        !title_becomes(bridge, events, 14, "hidden:custom,imported,later", "in a view opened after the session"))
        return false;

    elaris_ladybird_destroy_view(first);
    elaris_ladybird_destroy_view(second);
    events.titles.clear();
    if (!check(elaris_ladybird_reset_private_session(bridge), "reset private session") ||
        !open(bridge, 13, true, filtered, first) ||
        !title_becomes(bridge, events, 13, "hidden:custom,imported,later", "in the next private session"))
        return false;
    elaris_ladybird_destroy_view(first);
    elaris_ladybird_destroy_view(regular);
    return check(elaris_ladybird_reset_private_session(bridge), "reset private session") &&
           check(elaris_ladybird_set_content_blocking(bridge, 0, "[]"), "disable content blocking");
}

uint64_t next_request() {
    static uint64_t request = 100;
    return ++request;
}

// The target of an ELEMENTS event as its name, `id` attribute and namespace unless that is HTML's, or a
// description of what went wrong.
std::string target_of(std::string const& text) {
    if (text.find("inner") != std::string::npos || text.find("shadowed") != std::string::npos ||
        text.find("data-secret") != std::string::npos)
        return "too much: " + text;
    auto json = JsonValue::from_string(StringView{text.data(), text.size()});
    if (json.is_error() || !json.value().is_object())
        return "not JSON: " + text;
    auto elements = json.value().as_object().get_array("elements"sv);
    auto target = json.value().as_object().get_integer<size_t>("target"sv);
    if (!elements.has_value() || !target.has_value() || *target >= elements->size())
        return "no target: " + text;
    auto const& row = elements->at(*target).as_array();
    auto id = row.at(3).as_object().get_string("id"sv);
    auto name = row.at(2).as_string().to_byte_string();
    auto name_space = row.size() > 4 ? " in " + std::string(row.at(4).as_string().to_byte_string().characters()) : "";
    return std::string(name.characters()) +
           (id.has_value() ? "#" + std::string(id->to_byte_string().characters()) : "") + name_space;
}

// The node at a point, or 0.
int64_t pick(ElarisLadybird* bridge, Events& events, ElarisLadybirdView* view, int32_t x, int32_t y) {
    auto request = next_request();
    if (!check(elaris_ladybird_element_picker_hover(view, x, y), "hover") ||
        !check(elaris_ladybird_element_picker_pick(view, x, y, request), "pick") ||
        !wait_until(bridge, std::chrono::seconds(10), [&] { return events.picks.contains(request); }))
        return 0;
    return events.picks[request];
}

std::string read(ElarisLadybird* bridge, Events& events, ElarisLadybirdView* view, int64_t node) {
    auto request = next_request();
    if (!check(elaris_ladybird_highlight_element(view, node), "highlight") ||
        !check(elaris_ladybird_read_elements(view, node, request), "read elements") ||
        !wait_until(bridge, std::chrono::seconds(10), [&] { return events.elements.contains(request); }))
        return "no elements";
    return target_of(events.elements[request]);
}

// Pages don't say which request a tree is for, so one must never answer another's.
bool element_answers_match_their_requests(ElarisLadybird* bridge, Events& events, ElarisLadybirdView* view,
                                          int64_t first_node, int64_t second_node) {
    auto settled = [&] { settle(bridge, std::chrono::milliseconds(500)); };
    auto unasked_tree = [] {
        WebView::ViewImplementation::for_each_view([](auto& page) {
            page.inspect_dom_tree();
            return IterationDecision::Continue;
        });
    };
    events.picks.clear();
    events.elements.clear();

    // Only the last of several is answered, also when the picker was stopped in between.
    for (bool restart : {false, true}) {
        uint64_t last_pick = 0;
        uint64_t last_read = 0;
        for (auto [node, y] : {std::pair{second_node, 150}, std::pair{second_node, 150}, std::pair{first_node, 50}}) {
            if (restart && (!check(elaris_ladybird_set_element_picker(view, 0), "stop the picker") ||
                            !check(elaris_ladybird_set_element_picker(view, 1), "start the picker")))
                return false;
            last_pick = next_request();
            last_read = next_request();
            unasked_tree();
            if (!check(elaris_ladybird_element_picker_pick(view, 50, y, last_pick), "pick") ||
                !check(elaris_ladybird_read_elements(view, node, last_read), "read elements"))
                return false;
        }
        unasked_tree();
        settled();
        if (events.picks != std::map<uint64_t, int64_t>{{last_pick, first_node}} || events.elements.size() != 1 ||
            target_of(events.elements[last_read]) != "b") {
            std::cerr << "answers were matched to the wrong request: " << events.picks.size() << " picks, "
                      << events.elements.size() << " reads\n";
            return false;
        }
        events.picks.clear();
        events.elements.clear();
    }

    // Once answered, nothing is taken from the page until it is asked again.
    WebView::ViewImplementation::for_each_view([&](auto& page) {
        if (page.on_received_dom_tree) {
            std::cerr << "a tree is still expected\n";
            events.elements[0] = "unexpected";
        }
        return IterationDecision::Continue;
    });
    return events.elements.empty();
}

bool element_picker_finds_elements(ElarisLadybird* bridge, Events& events, bridge_test::HttpFixture const& server) {
    ElarisLadybirdView* view = nullptr;
    if (!open(bridge, 20, false, server.url("/picker"), view) ||
        !title_becomes(bridge, events, 20, "events:0", "the picker page"))
        return false;
    settle(bridge, std::chrono::milliseconds(500));
    if (elaris_ladybird_read_elements(view, 1, 1) == 0 || elaris_ladybird_highlight_element(view, 1) == 0) {
        std::cerr << "the page could be read without the picker\n";
        return false;
    }
    if (!check(elaris_ladybird_set_element_picker(view, 1), "start the picker"))
        return false;
    struct {
        int32_t y;
        char const* expected;
    } const points[] = {
        {50, "b"}, {150, "div#host"}, {250, "iframe#frame"}, {350, "svg#drawing in http://www.w3.org/2000/svg"}};
    std::vector<int64_t> nodes;
    for (auto const& point : points) {
        auto node = pick(bridge, events, view, 50, point.y);
        nodes.push_back(node);
        auto found = node ? read(bridge, events, view, node) : "nothing picked";
        if (found != point.expected) {
            std::cerr << "the picker found '" << found << "' instead of '" << point.expected << "'\n";
            return false;
        }
    }

    // A click on nothing is answered too.
    auto nothing = next_request();
    if (!check(elaris_ladybird_element_picker_pick(view, 50, 5000, nothing), "pick") ||
        !wait_until(bridge, std::chrono::seconds(10), [&] { return events.picks.contains(nothing); }) ||
        events.picks[nothing] != 0) {
        std::cerr << "a click outside the page was not answered with no element\n";
        return false;
    }

    if (!element_answers_match_their_requests(bridge, events, view, nodes[0], nodes[1]))
        return false;

    // Answers on their way when the picker stops are dropped.
    if (!check(elaris_ladybird_element_picker_pick(view, 50, 50, next_request()), "pick") ||
        !check(elaris_ladybird_read_elements(view, nodes[0], next_request()), "read elements") ||
        !check(elaris_ladybird_set_element_picker(view, 0), "stop the picker"))
        return false;
    settle(bridge, std::chrono::milliseconds(500));
    if (!events.picks.empty() || !events.elements.empty()) {
        std::cerr << "a stopped picker still answered\n";
        return false;
    }
    if (events.titles[20] != "events:0") {
        std::cerr << "the page noticed the picker: " << events.titles[20] << '\n';
        return false;
    }
    elaris_ladybird_destroy_view(view);
    return true;
}

bool xhtml_names_keep_their_case(ElarisLadybird* bridge, Events& events, bridge_test::HttpFixture const& server) {
    ElarisLadybirdView* view = nullptr;
    if (!check(elaris_ladybird_set_content_blocking(bridge, 1, "[]"), "enable content blocking") ||
        !open(bridge, 21, false, server.url("/xhtml"), view) ||
        !title_becomes(bridge, events, 21, "hidden:", "the XHTML page") ||
        !check(elaris_ladybird_set_element_picker(view, 1), "start the picker"))
        return false;
    for (auto [y, expected] : {std::pair{50, "DIV#upper"}, std::pair{150, "div#first"}, std::pair{250, "div#second"}}) {
        auto found = read(bridge, events, view, pick(bridge, events, view, 50, y));
        if (found != expected) {
            std::cerr << "the picker found '" << found << "' instead of '" << expected << "'\n";
            return false;
        }
    }
    auto hidden =
        check(elaris_ladybird_set_custom_content_blocker_filters(bridge, "127.0.0.1##body > div:nth-of-type(2)"),
              "hide the second div") &&
        title_becomes(bridge, events, 21, "hidden:second", "after hiding the second div");
    elaris_ladybird_destroy_view(view);
    return hidden && check(elaris_ladybird_set_custom_content_blocker_filters(bridge, ""), "clear the filters") &&
           check(elaris_ladybird_set_content_blocking(bridge, 0, "[]"), "disable content blocking");
}

} // namespace

int main(int argc, char** argv) {
    apply_dev_options_from_environment();
    if (argc != 4) {
        std::cerr << "usage: elaris_ladybird_engine_features RESOURCE_DIR PROFILE_DIR PDF_FILE\n";
        return 2;
    }

    bridge_test::HttpFixture server([](int socket, std::string const& path, std::string const&) {
        std::string body = path == "/filtered" ? filtered_page
                           : path == "/picker" ? picker_page
                           : path == "/still"  ? still_page
                           : path == "/xhtml"  ? xhtml_page
                                               : "";
        auto type = path == "/xhtml" ? "application/xhtml+xml" : "text/html";
        std::string response = body.empty() ? "HTTP/1.1 404 Not Found" : "HTTP/1.1 200 OK";
        response += std::string("\r\nContent-Type: ") + type + "\r\nContent-Length: " + std::to_string(body.size()) +
                    "\r\nConnection: close\r\n\r\n" + body;
        bridge_test::HttpFixture::send_all(socket, response.data(), response.size());
    });
    if (!server.valid()) {
        std::cerr << server.error() << '\n';
        return 1;
    }

    Events events;
    ElarisLadybird* bridge = nullptr;
    auto profile_dir = std::filesystem::absolute(argv[2]).string();
    if (!check(elaris_ladybird_create(argv[1], profile_dir.c_str(), on_event, &events, &bridge), "initialize"))
        return 1;

    auto pdf_url = "file://" + std::filesystem::absolute(argv[3]).string();
    bool passed = site_compatibility_loads() && pdf_opens_in_viewer(bridge, events, pdf_url) &&
                  content_blocker_settings_apply(bridge) && custom_content_blocker_filters_apply(bridge) &&
                  private_filters_stay_private(bridge, events, server, profile_dir) &&
                  still_pages_show_filter_changes(bridge, events, server) &&
                  element_picker_finds_elements(bridge, events, server) &&
                  xhtml_names_keep_their_case(bridge, events, server);
    elaris_ladybird_destroy(bridge);
    std::filesystem::remove_all(profile_dir);
    return passed ? 0 : 1;
}
