#pragma once

#include <LibJS/Forward.h>

#include "chrome_api.h"

namespace WebContent {
class ConnectionFromClient;
}
namespace WebWorker {
class ConnectionFromClient;
}

namespace Elaris::Extensions {

// Makes this renderer a place extension contexts can live: gives it the transport to the browser process over the
// connection, and (for a page's process) the hook that offers a document of an extension its context. Each is called
// once, when the connection is made.
void set_up_page_extension_support(WebContent::ConnectionFromClient&);
void set_up_worker_extension_support(WebWorker::ConnectionFromClient&);

// A service worker's global scope is ready and no script has run. Gives it its context if the browser process made one.
void did_set_up_service_worker_realm(JS::Realm&);

// The transport every page context in this process speaks over.
ContextTransport* page_transport();

} // namespace Elaris::Extensions
