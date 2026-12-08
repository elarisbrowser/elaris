#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/Optional.h>
#include <AK/Vector.h>

#include <LibHTTP/Header.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>

// The broker is built into LibWebView, whose symbols are hidden unless exported; the bridge installs the provider.
#define ELARIS_BROKER_API __attribute__((visibility("default")))

namespace Elaris::Extensions {

struct BrokeredResource {
    Vector<HTTP::Header> headers;
    ByteBuffer body;
};

// One request for a package file, as the browser process knows it.
struct ResourceAsk {
    URL::URL url;
    // The origin of the document that is asking, from the browser process's own record of it. None is the user: a typed
    // URL, a bookmark, a navigation the browser UI started.
    Optional<URL::Origin> initiator;
    // Whether the document being loaded into belongs to a private window.
    bool is_private{false};
    // Whether every extension document gets a process of its own. Without that, an extension page would share a process
    // with websites, so none is served.
    bool processes_are_isolated{false};
};

// Decides what a renderer gets for a `chrome-extension:` URL. A refusal and a missing file look the same to the
// renderer: no value.
using ResourceProvider = Function<Optional<BrokeredResource>(ResourceAsk const&)>;

// Installed by the browser process when the experimental extension runtime is on. With no provider, every request is
// refused, so the scheme serves nothing unless the runtime is enabled.
ELARIS_BROKER_API void set_resource_provider(ResourceProvider);

ELARIS_BROKER_API Optional<BrokeredResource> provide_resource(ResourceAsk const&);

// The browser UI started a navigation of a navigable to an extension URL itself: a typed URL, a bookmark. A renderer
// reports who started a navigation, so it cannot be believed; this is the browser process's own record. It is kept for
// extension URLs only, per navigable and URL, and used up by the load it was for.
ELARIS_BROKER_API void note_browser_navigation(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&);
ELARIS_BROKER_API bool take_browser_navigation(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&);

} // namespace Elaris::Extensions
