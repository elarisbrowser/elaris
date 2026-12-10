#include "extension_loader.h"

#include <AK/HashMap.h>

#include "extension_probe.h"
#include "resource_hook.h"

namespace Elaris::Extensions {

namespace {

// A request is asked and answered on one thread: a renderer's main thread, or the thread of a worker, each over its own
// connection to the browser process. So no lock guards these, and each thread has its own.
HashMap<u64, Web::ElarisExtensions::ResourceCompletion>& pending_requests() {
    static thread_local auto* pending = new HashMap<u64, Web::ElarisExtensions::ResourceCompletion>;
    return *pending;
}

thread_local u64 next_request_id = 0;

ResourceRequestSender& sender() {
    static thread_local auto* sender = new ResourceRequestSender;
    return *sender;
}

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
    sender() = move(send);
    Web::ElarisExtensions::set_resource_handler([](Web::ElarisExtensions::ResourceRequest const& request,
                                                   Web::ElarisExtensions::ResourceCompletion completion) {
        auto request_id = ++next_request_id;
        if (!sender()(request.page_id, request_id, request.url, request.environment_id)) {
            completion(Error::from_string_literal("the browser process is not connected"));
            return;
        }
        pending_requests().set(request_id, move(completion));
    });
}

void forge_resource_request(Web::PageId page_id, URL::URL const& url, Web::HTML::EnvironmentId const& environment_id,
                            ProbeReport report) {
    auto request_id = ++next_request_id;
    pending_requests().set(request_id, [report =
                                            move(report)](ErrorOr<Web::ElarisExtensions::ResourceResponse> result) {
        report(result.is_error() ? "refused"_string : MUST(String::formatted("served {}", result.value().body.size())),
               {});
    });
    if (!sender() || !sender()(page_id, request_id, url, environment_id))
        pending_requests().remove(request_id);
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
