#pragma once

#include <AK/String.h>
#include <AK/StringView.h>
#include <AK/Vector.h>

#include <LibJS/Forward.h>
#include <LibWeb/Forward.h>
#include <LibWebCommon/HTML/CrossProcessId.h>

namespace Elaris::Extensions {

// Runs an extension's scripts in its isolated JavaScript world in the active document of `page`, creating the world
// first if the extension has none there. Arrives from the browser process as `elaris_run_extension_scripts`.
//
// A request that does not hold is dropped silently: the document must be the active top-level document and have exactly
// the cross-process ID the browser planned for (a URL would not tell two navigations to the same address apart), and
// `generation` must not be older than the newest revocation of the extension.
void run_scripts(Web::Page& page, Web::HTML::CrossProcessId document_id, StringView extension, u64 generation,
                 u64 context_id, String const& manifest, String const& apis, Vector<String> const& script_names,
                 Vector<String> const& script_sources);

// Teaches the engine to refuse work of revoked extension realms. Installed when the process starts, so it holds for
// every extension realm the process ever creates.
void install_revocation_gate();

// Revokes every world of `extension` in this process, in documents that are active or not, and refuses work planned
// under a generation older than `floor`. Arrives from the browser process as `elaris_revoke_extension`. Revoked worlds
// are marked, not detached: the engine refuses to enter a function of a marked realm (see `is_realm_revoked`), and
// pruning detaches them once their document is no longer active.
void revoke(StringView extension, u64 floor);

// Whether `realm` belongs to an extension world that has been revoked. LibJS asks this, through the hook the patch
// adds to it, before the host enters a function and before it runs a promise job, so nothing a revoked realm left
// behind can run: queued callbacks, timers, event listeners, observers and promise continuations alike.
bool is_realm_revoked(JS::Realm const&);

} // namespace Elaris::Extensions
