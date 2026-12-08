#include "extension_loader.h"
#include "resource_hook.h"

#include <AK/HashMap.h>
#include <LibWeb/Page/Page.h>

namespace Elaris::Extensions {

namespace {

// Requests are asked and answered on the main thread, so no lock guards these.
HashMap<u64, Web::ElarisExtensions::ResourceCompletion>& pending_requests() {
    static auto& pending = *new HashMap<u64, Web::ElarisExtensions::ResourceCompletion>;
    return pending;
}

u64 next_request_id = 0;

// Header lines come from the browser process, which wrote them. They are still checked: a malformed one fails
// the load rather than reaching header parsing in the engine.
ErrorOr<Vector<HTTP::Header>> checked_headers(Vector<String> const& names, Vector<String> const& values) {
    if (names.size() != values.size())
        return Error::from_string_literal("header names and values differ in number");
    Vector<HTTP::Header> headers;
    for (size_t index = 0; index < names.size(); ++index) {
        auto name = names[index].to_byte_string();
        auto value = values[index].to_byte_string();
        if (!HTTP::is_header_name(name) || !HTTP::is_header_value(value))
            return Error::from_string_literal("a response header is malformed");
        headers.append({move(name), move(value)});
    }
    return headers;
}

} // namespace

void install_resource_handler(ResourceRequestSender send) {
    static auto& sender = *new ResourceRequestSender;
    sender = move(send);
    Web::ElarisExtensions::set_resource_handler([](Web::Page& page, Web::ElarisExtensions::ResourceRequest request,
                                                   Web::ElarisExtensions::ResourceCompletion completion) {
        if (!request.initiator_origin.has_value()) {
            completion(Error::from_string_literal("the request has no origin"));
            return;
        }
        auto request_id = ++next_request_id;
        if (!sender(page.client().id(), request_id, request.url, *request.initiator_origin)) {
            completion(Error::from_string_literal("the browser process is not connected"));
            return;
        }
        pending_requests().set(request_id, move(completion));
    });
}

void did_receive_resource_response(u64 request_id, bool success, Vector<String> const& header_names,
                                   Vector<String> const& header_values, ByteBuffer body) {
    auto completion = pending_requests().take(request_id);
    if (!completion.has_value())
        return;
    if (!success) {
        (*completion)(Error::from_string_literal("the browser process refused the request"));
        return;
    }
    auto headers = checked_headers(header_names, header_values);
    if (headers.is_error()) {
        (*completion)(headers.release_error());
        return;
    }
    (*completion)(Web::ElarisExtensions::ResourceResponse{headers.release_value(), move(body)});
}

} // namespace Elaris::Extensions
