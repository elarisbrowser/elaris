#include "resource_broker.h"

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

} // namespace Elaris::Extensions
