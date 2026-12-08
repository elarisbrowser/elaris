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

} // namespace Elaris::Extensions
