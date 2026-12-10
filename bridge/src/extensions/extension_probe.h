#pragma once

#include <AK/Function.h>
#include <AK/String.h>

#include <LibURL/URL.h>
#include <LibWeb/Forward.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>
#include <LibWebCommon/Page/PageId.h>

namespace Elaris::Extensions {

// Test-only. A renderer that a test treats as compromised: the browser process asks it to send the message a hostile
// renderer would (a request for a package file naming whatever environment and page it likes), and to report what
// extension state it holds. It exists so the browser process's checks are exercised over real IPC against a renderer,
// not by calling its handlers.
//
// The browser process sends the message only when ELARIS_EXTENSION_PROBES=1 is set in its own environment. The renderer
// has nothing to gate: a compromised one can send these messages itself, so handling them grants it nothing.

using ProbeReport = Function<void(String report, Web::HTML::EnvironmentId)>;

// What the renderer holds for extensions: its worlds and the timers each owns.
String diagnostics();

// Sends a request for a package file as a renderer that lies about its page and environment would, and reports whether
// the browser process served it.
void forge_resource_request(Web::PageId, URL::URL const&, Web::HTML::EnvironmentId const&, ProbeReport);

} // namespace Elaris::Extensions
