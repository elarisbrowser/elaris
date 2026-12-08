#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/Optional.h>
#include <AK/Vector.h>
#include <LibHTTP/Header.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>

namespace Elaris::Extensions {

struct BrokeredResource {
    Vector<HTTP::Header> headers;
    ByteBuffer body;
};

// Decides what a renderer gets for a `chrome-extension:` URL. `initiator_origin` is the origin the renderer said it
// asks for, which the caller has already checked the renderer hosts a document of. A refusal and a missing file look
// the same to the renderer: no value.
using ResourceProvider = Function<Optional<BrokeredResource>(URL::URL const&, URL::Origin const& initiator_origin)>;

// Installed by the browser process when the experimental extension runtime is on. With no provider, every request is
// refused, so the scheme serves nothing unless the runtime is enabled.
void set_resource_provider(ResourceProvider);

Optional<BrokeredResource> provide_resource(URL::URL const&, URL::Origin const& initiator_origin);

} // namespace Elaris::Extensions
