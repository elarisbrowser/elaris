#pragma once

#include <AK/String.h>
#include <AK/Vector.h>

#include <LibFetch/Export.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>

namespace Web::ElarisExtensions {

// What an extension's own pages and background worker may read from the network without the other side's consent: the
// hosts the browser process says the user has granted it (its `host_permissions` and what was added since), as Chrome
// match patterns. The browser process sets and clears these in the processes that host the extension and nowhere else;
// nothing a page or worker says can. They exempt a request from the CORS check, as Chromium's origin access list does,
// and from nothing else: not TLS verification, not the cookie rules, not the network isolation of the request server.
//
// A request is exempt when its origin is the extension's (`chrome-extension://<id>`) and the URL it is going to now
// matches the extension's patterns. The question is asked again at every redirect, and again when the response arrives,
// so a grant withdrawn while a request is in flight fails it.
inline constexpr size_t maximum_host_patterns = 4096;
inline constexpr size_t maximum_host_pattern_bytes = 2048;

// Replaces the extension's patterns. A generation older than the one held is ignored, so a late message from before a
// revocation cannot bring a grant back. Patterns that are not valid for http(s) are dropped.
FETCH_API void set_host_access(String const& extension, u64 generation, Vector<String> const& patterns);
// Forgets the extension's patterns, and refuses any set under a generation below `floor`.
FETCH_API void forget_host_access(String const& extension, u64 floor);
FETCH_API bool host_access_allows(URL::Origin const& request_origin, URL::URL const& url);

// Whether `url` is one of `pattern`'s. Exposed for the matcher's own tests.
FETCH_API bool host_pattern_matches(StringView pattern, URL::URL const& url);

} // namespace Web::ElarisExtensions
