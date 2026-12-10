#pragma once

#include <AK/NonnullRefPtr.h>

#include <LibFetch/Export.h>
#include <LibFetch/Fetch/Fetching/PendingResponse.h>
#include <LibFetch/Fetch/Infrastructure/FetchParams.h>
#include <LibFetch/Fetch/Infrastructure/HTTP/Requests.h>

namespace Web::ElarisExtensions {

// Scheme fetch for a `chrome-extension:` URL. A navigation's body is supplied by the browser process, which makes the
// document; any other request asks the browser process, through the resource handler, which decides from what it knows
// of the document that is fetching.
FETCH_API NonnullRefPtr<Fetch::Fetching::PendingResponse> scheme_fetch(Fetch::Infrastructure::FetchParams const&);

// Whether the request is exempt from CORS because it is from an extension's own page or worker, to a host that
// extension was granted (see host_access.h). Evaluated for the URL the request is going to at the moment of asking.
FETCH_API bool request_has_host_access(Fetch::Infrastructure::Request const&);

} // namespace Web::ElarisExtensions
