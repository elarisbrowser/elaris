#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/Optional.h>
#include <AK/Vector.h>
#include <LibHTTP/Header.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>

namespace Web::ElarisExtensions {

struct ResourceRequest {
    URL::URL url;
    // The origin the request says it comes from. The browser process does not take this on trust.
    Optional<URL::Origin> initiator_origin;
};

struct ResourceResponse {
    Vector<HTTP::Header> headers;
    ByteBuffer body;
};

using ResourceCompletion = Function<void(ErrorOr<ResourceResponse>)>;

// Answers a request for a file of an extension package. LibWeb has no way to read one, and must not: the renderer is
// sandboxed, and the browser process decides who may have what. The renderer installs a handler that asks the browser
// process over IPC; with none installed, extension URLs fail to load.
using ResourceHandler = Function<void(Page&, ResourceRequest, ResourceCompletion)>;

WEB_API void set_resource_handler(ResourceHandler);
WEB_API ResourceHandler const& resource_handler();

} // namespace Web::ElarisExtensions
