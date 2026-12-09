#include "window_hook.h"

namespace Elaris::Extensions {

static WindowRealmHook g_hook = nullptr;

void set_window_realm_hook(WindowRealmHook hook) {
    g_hook = hook;
}

void did_set_up_window_realm(Web::Page& page, JS::Realm& realm, Web::HTML::EnvironmentId const& environment_id,
                             URL::URL const& creation_url) {
    // Only an extension's own URL is ever offered, so a website's document does not so much as reach the hook.
    if (g_hook && creation_url.scheme() == "chrome-extension"sv)
        g_hook(page, realm, environment_id, creation_url);
}

} // namespace Elaris::Extensions
