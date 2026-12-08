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

// Only the most recent few are kept: one is used up when its page is served, and the rest are navigations that were
// never to an extension.
static constexpr size_t MAX_BROWSER_NAVIGATIONS = 64;

static Vector<BrowserNavigation>& browser_navigations() {
    static auto& navigations = *new Vector<BrowserNavigation>;
    return navigations;
}

void note_browser_navigation(uint64_t navigable_namespace, uint64_t navigable, URL::URL const& url) {
    if (url.scheme() != "chrome-extension"sv)
        return;
    auto& navigations = browser_navigations();
    if (navigations.size() == MAX_BROWSER_NAVIGATIONS)
        navigations.remove(0);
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
