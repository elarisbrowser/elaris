#include "extension_fetch.h"

#include <LibFetch/Fetch/Infrastructure/HTTP/FetchBody.h>
#include <LibFetch/Fetch/Infrastructure/HTTP/Requests.h>
#include <LibFetch/Fetch/Infrastructure/HTTP/Responses.h>

#include "host_access.h"
#include "resource_hook.h"

namespace Web::ElarisExtensions {

using namespace Fetch;

static NonnullRefPtr<Fetching::PendingResponse> refuse(Infrastructure::FetchParams const& fetch_params,
                                                       StringView reason) {
    return Fetching::PendingResponse::create(fetch_params,
                                             Infrastructure::Response::network_error(MUST(String::from_utf8(reason))));
}

bool request_has_host_access(Infrastructure::Request const& request) {
    auto const* origin = request.origin().get_pointer<URL::Origin>();
    return origin && host_access_allows(*origin, request.current_url());
}

NonnullRefPtr<Fetching::PendingResponse> scheme_fetch(Infrastructure::FetchParams const& fetch_params) {
    auto request = fetch_params.request();

    // A navigation's document is made in the process that is to host it, from the response the browser process hands
    // over with the body, as for a file: URL. The renderer fetching on its behalf reads nothing.
    if (request->mode() == Infrastructure::Request::Mode::Navigate) {
        if (!request->reserved_client_snapshot())
            return refuse(fetch_params, "An extension page can be navigated to, not embedded as an object"sv);
        auto response = Infrastructure::Response::create();
        response->set_status_message("OK"sv);
        return Fetching::PendingResponse::create(fetch_params, response);
    }

    auto const& client = request->client_snapshot();
    // A worker has no page; its connection to the browser process says which worker is asking.
    auto page_id = fetch_params.originating_page_id().value_or(Web::PageId{0});
    if (!client || !client->environment_id.has_value())
        return refuse(fetch_params, "The request has no document to answer for"sv);
    auto const& handler = resource_handler();
    if (!handler)
        return refuse(fetch_params, "Extensions are not available"sv);

    auto pending = Fetching::PendingResponse::create(fetch_params);
    handler({request->current_url(), page_id, *client->environment_id},
            [pending, fetch_params = NonnullRefPtr{fetch_params}](ErrorOr<ResourceResponse> resource) {
                if (pending->is_resolved())
                    return;
                if (resource.is_error()) {
                    pending->resolve(
                        Infrastructure::Response::network_error("The extension resource could not be loaded"_string));
                    return;
                }
                auto response = Infrastructure::Response::create();
                response->set_status(200);
                response->set_status_message("OK"sv);
                for (auto& header : resource.value().headers)
                    response->header_list()->append(move(header));
                response->set_body(Infrastructure::byte_sequence_as_response_body(resource.value().body.bytes()));
                pending->resolve(response);
            });
    return pending;
}

} // namespace Web::ElarisExtensions
