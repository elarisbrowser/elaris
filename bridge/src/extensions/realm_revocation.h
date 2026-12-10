#pragma once

#include <LibJS/Export.h>
#include <LibJS/Forward.h>
#include <LibJS/Runtime/FunctionObject.h>

namespace JS {

// The question the engine asks before the host enters a function: is the realm that function belongs to revoked? A
// call into a function of a revoked realm does nothing and returns undefined (a construct throws), and the host's
// promise job queue drops the jobs of a revoked realm. Until a check is installed the engine asks nothing, so a
// process that never hosts an extension pays one null test per call.
//
// Not upstream API. It lets the embedder stop everything a realm left behind at one place, instead of wrapping each way
// of scheduling work in script that the realm's own code could undo.
using RealmRevocationCheck = bool (*)(Realm const&);

JS_API extern RealmRevocationCheck g_realm_revocation_check;

inline void set_realm_revocation_check(RealmRevocationCheck check) {
    g_realm_revocation_check = check;
}

[[nodiscard]] inline bool is_realm_revoked(Realm const& realm) {
    return g_realm_revocation_check && g_realm_revocation_check(realm);
}

[[nodiscard]] inline bool is_revoked(FunctionObject const& function) {
    if (!g_realm_revocation_check)
        return false;
    auto const* realm = function.realm();
    return realm && g_realm_revocation_check(*realm);
}

} // namespace JS
