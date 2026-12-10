#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/Optional.h>
#include <AK/Vector.h>

#include <LibFetch/Export.h>
#include <LibHTTP/Header.h>
#include <LibURL/URL.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>
#include <LibWebCommon/Page/PageId.h>

namespace Web::ElarisExtensions {

struct ResourceRequest {
    URL::URL url;
    Web::PageId page_id;
    // The settings object that is fetching. The browser process resolves it to the origin it knows that document to
    // have; the renderer does not say which origin is asking.
    HTML::EnvironmentId environment_id;
};

struct ResourceResponse {
    Vector<HTTP::Header> headers;
    ByteBuffer body;
};

using ResourceCompletion = Function<void(ErrorOr<ResourceResponse>)>;

// Answers a request for a file of an extension package. The engine has no way to read one, and must not: the renderer
// is sandboxed, and the browser process decides who may have what. WebContent installs a handler that asks the browser
// process over IPC; with none installed, extension URLs fail to load.
using ResourceHandler = Function<void(ResourceRequest, ResourceCompletion)>;

FETCH_API void set_resource_handler(ResourceHandler);
FETCH_API ResourceHandler const& resource_handler();

} // namespace Web::ElarisExtensions
