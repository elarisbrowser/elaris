# Extension network access

Extension pages and background workers can reach the network. This is how, and where it differs from Chromium.

## What the engine does

- **Cause of the old refusal.** The request server lets a client use only the network isolation keys the browser process registered for it. Documents and extension pages register their own site; a background worker, which runs in a fresh process, did not. `start_extension_worker` now registers the worker's extension origin, so the refusal ("not bound to the network isolation key") no longer happens.
- **Grants decide CORS, not the renderer.** The browser process holds each extension's granted hosts (the user's grants intersected with its `host_permissions`, `Grants::network_hosts`) and pushes them, with the extension's generation, only to the processes pinned to that extension. The engine's fetch treats a request whose origin is that extension and whose URL matches a granted host as CORS-exempt: no preflight, no `cors_check`, a basic (readable) response.
- **Everything else is ordinary CORS.** A host the extension was not granted is fetched as any cross-origin request. A content script stays under its page's origin and CORS; there is no global CORS switch.
- **Redirects.** The grant is evaluated for every hop and again for the response, so a redirect from a granted host to an ungranted one is held to CORS from that hop on.
- **Trust.** `elaris_ladybird_extension_set_host_access` is a browser-process call; the IPC to renderers is `[NotRouted]`, so a renderer cannot send it, and a process only accepts a table for the extension and generation it is pinned to. Patterns are bounded (4096 patterns of at most 2048 bytes).
- **Revocation.** Disabling, removing or updating an extension kills its pinned processes, which cancels the requests they had in flight (the engine test sees the server's connection abandoned). The table is forgotten with the extension.
- **Unchanged.** TLS verification, the cookie jar's isolation by network isolation key, and private browsing's separate session all sit below this layer and are not altered.

## Tests

`elaris_ladybird_extension_network` (C++) and `ladybird_extension_network` (Rust full stack) run a local server that sends no CORS headers: a granted worker reads it, an ungranted one is refused, grants outside `host_permissions` are never sent, a redirect to an ungranted host is refused, and removal cancels a held request.

## Not verified yet

Cookie handling for extension origins, a TLS-certificate failure test, and a private-browsing boundary test. Chromium's behaviour for cookies on extension requests was not compared.
