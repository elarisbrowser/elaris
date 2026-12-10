#include "host_access_broker.h"

#include <LibWebView/WebContentClient.h>

namespace Elaris::Extensions {

HostAccessBroker& HostAccessBroker::the() {
    static auto& broker = *new HostAccessBroker;
    return broker;
}

void HostAccessBroker::set(String const& extension, u64 generation, Vector<String> patterns) {
    if (auto held = m_grants.get(extension); held.has_value() && held->generation > generation)
        return;
    m_grants.set(extension, {generation, patterns});
    WebView::WebContentClient::for_each_client([&](WebView::WebContentClient& client) {
        if (client.hosted_extension() == extension)
            client.async_elaris_set_extension_host_access(extension, generation, patterns);
        return IterationDecision::Continue;
    });
}

void HostAccessBroker::forget(String const& extension) {
    m_grants.remove(extension);
}

void HostAccessBroker::send_to(WebView::WebContentClient& client) const {
    auto const& extension = client.hosted_extension();
    if (!extension.has_value())
        return;
    if (auto held = m_grants.get(*extension); held.has_value())
        client.async_elaris_set_extension_host_access(*extension, held->generation, held->patterns);
}

} // namespace Elaris::Extensions
