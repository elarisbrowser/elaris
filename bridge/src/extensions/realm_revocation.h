#pragma once

#include <LibJS/Export.h>
#include <LibJS/Forward.h>

namespace JS {

// Installs the question the engine asks before the host enters a function: is the realm that function belongs to
// revoked? A call into a function of a revoked realm does nothing and returns undefined; the same check keeps promise
// jobs of a revoked realm from running. Until a check is installed the engine asks nothing, so a process that never hosts
// an extension pays a single null test per call.
//
// Not upstream API. It lets the embedder stop everything a realm left behind in one place, instead of wrapping each way
// of scheduling work in script that the realm's own code could undo.
JS_API void set_realm_revocation_check(bool (*check)(Realm const&));

// The installed check, or null. Used by the host's promise job queue, which lives outside LibJS.
JS_API bool (*realm_revocation_check())(Realm const&);

} // namespace JS
