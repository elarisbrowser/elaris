#include "resource_broker.h"

#include <AK/HashMap.h>
#include <AK/String.h>

namespace Elaris::Extensions {

static ResourceProvider& provider() {
    static auto& provider = *new ResourceProvider;
    return provider;
}

void set_resource_provider(ResourceProvider new_provider) {
    provider() = move(new_provider);
}

Optional<BrokeredResource> provide_resource(ResourceAsk const& ask) {
    if (ask.url.scheme() != "chrome-extension"sv || !ask.processes_are_isolated || !provider())
        return {};
    return provider()(ask);
}

struct BrowserNavigation {
    uint64_t navigable_namespace;
    uint64_t navigable;
    URL::URL url;
};

static Vector<BrowserNavigation>& browser_navigations() {
    static auto& navigations = *new Vector<BrowserNavigation>;
    return navigations;
}

// Set between `prepare_navigation` and the `begin_navigation` that follows it.
static Optional<Utf16String>& prepared_navigation_id() {
    static auto& id = *new Optional<Utf16String>;
    return id;
}

void note_prepared_browser_navigation(Utf16String const& navigation_id) {
    prepared_navigation_id() = navigation_id;
}

bool take_prepared_browser_navigation(Utf16String const& navigation_id) {
    auto prepared = prepared_navigation_id().has_value() && *prepared_navigation_id() == navigation_id;
    prepared_navigation_id().clear();
    return prepared;
}

void begin_navigation_record(uint64_t navigable_namespace, uint64_t navigable, URL::URL const& url,
                             bool started_by_browser) {
    auto& navigations = browser_navigations();
    navigations.remove_all_matching([&](auto const& entry) {
        return entry.navigable_namespace == navigable_namespace && entry.navigable == navigable;
    });
    if (started_by_browser && url.scheme() == "chrome-extension"sv)
        navigations.append({navigable_namespace, navigable, url});
}

bool take_browser_navigation(uint64_t navigable_namespace, uint64_t navigable, URL::URL const& url) {
    auto& navigations = browser_navigations();
    for (size_t i = 0; i < navigations.size(); ++i) {
        if (navigations[i].navigable_namespace == navigable_namespace && navigations[i].navigable == navigable &&
            navigations[i].url == url) {
            navigations.remove(i);
            return true;
        }
    }
    return false;
}

static HashMap<String, uint64_t>& revocation_epochs() {
    static auto& epochs = *new HashMap<String, uint64_t>;
    return epochs;
}

void note_extension_revoked(StringView extension_id) {
    auto id = MUST(String::from_utf8(extension_id));
    revocation_epochs().ensure(id, [] { return 0; }) += 1;
}

uint64_t extension_revocation_epoch(StringView extension_id) {
    return revocation_epochs().get(MUST(String::from_utf8(extension_id))).value_or(0);
}

struct ServedPage {
    uint64_t navigable_namespace;
    uint64_t navigable;
    URL::URL url;
    String extension_id;
    uint64_t epoch;
};

static Vector<ServedPage>& served_pages() {
    static auto& pages = *new Vector<ServedPage>;
    return pages;
}

void note_extension_page_served(uint64_t navigable_namespace, uint64_t navigable, URL::URL const& url,
                                StringView extension_id, uint64_t epoch) {
    // One page is in flight per navigable; a newer one replaces it.
    served_pages().remove_all_matching([&](auto const& page) {
        return page.navigable_namespace == navigable_namespace && page.navigable == navigable;
    });
    served_pages().append({navigable_namespace, navigable, url, MUST(String::from_utf8(extension_id)), epoch});
}

bool take_current_extension_page(uint64_t navigable_namespace, uint64_t navigable, URL::URL const& url,
                                 StringView extension_id) {
    auto& pages = served_pages();
    for (size_t i = 0; i < pages.size(); ++i) {
        auto const& page = pages[i];
        if (page.navigable_namespace != navigable_namespace || page.navigable != navigable ||
            !page.url.equals(url, URL::ExcludeFragment::Yes) || page.extension_id != extension_id)
            continue;
        auto current = page.epoch == extension_revocation_epoch(extension_id);
        pages.remove(i);
        return current;
    }
    return false;
}

static ProbeResultSink& probe_result_sink() {
    static auto& sink = *new ProbeResultSink;
    return sink;
}

void set_probe_result_sink(ProbeResultSink sink) {
    probe_result_sink() = move(sink);
}

void deliver_probe_result(uint64_t probe_id, String const& report, Web::HTML::EnvironmentId const& environment_id) {
    if (probe_result_sink())
        probe_result_sink()(probe_id, report, environment_id);
}

} // namespace Elaris::Extensions
