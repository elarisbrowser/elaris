#pragma once

#include <AK/StringView.h>

#include <LibWeb/Forward.h>

namespace Elaris::Extensions {

// Handles one "elaris-extension" request from the browser process, in the renderer that hosts `page`.
//
// A request is JSON. `run` executes scripts in the isolated JavaScript world an extension has in the page's active
// document; `revoke` stops an extension's scripts and drops its worlds. Requests are validated here as well as
// in the browser: a script runs only in the active top-level document of `page`, only if that document is still at the
// URL the browser planned it for, and only while its generation is not older than the newest revocation.
void handle_request(Web::Page& page, StringView request_json);

} // namespace Elaris::Extensions
