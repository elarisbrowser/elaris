#pragma once

#include <LibJS/Forward.h>
#include <LibURL/URL.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>

namespace Elaris::Extensions {

// Asked once a document's window has its realm and web interfaces, and before any script of the document runs, so an
// extension's own page can be given what it is entitled to. LibWeb does not know what that is; the renderer installs
// the hook. With none installed nothing happens.
using WindowRealmHook = void (*)(Web::Page&, JS::Realm&, Web::HTML::EnvironmentId const&, URL::URL const& creation_url);

WEB_API void set_window_realm_hook(WindowRealmHook);
WEB_API void did_set_up_window_realm(Web::Page&, JS::Realm&, Web::HTML::EnvironmentId const&,
                                     URL::URL const& creation_url);

} // namespace Elaris::Extensions
