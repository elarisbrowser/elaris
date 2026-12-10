#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/String.h>
#include <AK/Vector.h>

#include <LibURL/URL.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>
#include <LibWebCommon/Page/PageId.h>

namespace Elaris::Extensions {

// Sends a request for a package file to the browser process; false if it cannot be sent.
using ResourceRequestSender =
    Function<bool(Web::PageId, u64 request_id, URL::URL const&, Web::HTML::EnvironmentId const&)>;

// Has LibWeb ask the browser process, through `send`, for package files of `chrome-extension:` URLs, and delivers the
// answers.
void install_resource_handler(ResourceRequestSender send);

// The browser process's answer to a request, delivered as `elaris_extension_resource_response`. An answer for a request
// that is not pending is ignored.
void did_receive_resource_response(u64 request_id, bool success, Vector<String> const& header_names,
                                   Vector<String> const& header_values, ByteBuffer body);

} // namespace Elaris::Extensions
