#include "resource_broker.h"

namespace Elaris::Extensions {

static ResourceProvider& provider() {
    static auto& provider = *new ResourceProvider;
    return provider;
}

void set_resource_provider(ResourceProvider new_provider) { provider() = move(new_provider); }

Optional<BrokeredResource> provide_resource(URL::URL const& url, URL::Origin const& initiator_origin) {
    if (url.scheme() != "chrome-extension"sv || !provider())
        return {};
    return provider()(url, initiator_origin);
}

} // namespace Elaris::Extensions
