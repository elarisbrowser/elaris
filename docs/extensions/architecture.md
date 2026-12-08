# WebExtensions architecture

Elaris is building toward running Chromium Manifest V3 extensions on Ladybird, without Chromium. This page describes what exists after the first milestone, how it is put together, and where it stops. [Roadmap](roadmap.md) lists what is left; the [engine gap analysis](engine-gap-analysis.md) and [password manager audit](password-manager-audit.md) are the research behind it.

**Status: experimental, and not reachable from the browser UI.** The runtime is a library and a test harness. Nothing in the running browser loads an extension yet, so ordinary browsing, private browsing, content blocking and session restoration take no new code path. No `chrome.*` API exists, so no real extension works. In particular, none of Bitwarden, 1Password, Proton Pass or Apple Passwords has been loaded; all four need a service worker and `chrome.runtime` first.

## What works

An unpacked Manifest V3 extension with static content scripts can be loaded, enabled, disabled and removed. Its scripts run in an isolated JavaScript world of the page's own renderer: they see and change the page's DOM, and neither side can see the other's JavaScript objects.

| Behaviour | Checked by |
| --- | --- |
| Manifest V3 parsing and validation, match patterns, IDs, grants, lifecycle, injection planning, persistence | 67 unit tests in `elaris-webext-manifest` and `elaris-extensions` |
| A script runs in an isolated world; the page cannot see its globals, new window properties, extension APIs (`chrome`, `browser`, `ladybird`, `internals`) or prototype changes, and it cannot see the page's | `elaris_ladybird_extensions` (C++, real view) and `ladybird_extensions` (Rust, real view) |
| One revocation stops the extension in every renderer process, while another extension keeps running | `elaris_ladybird_extensions`: three views over two sites, so two WebContent processes, one shared; the test checks the process IDs and fails if revoke skips a process |
| A request for a document that has moved on is ignored | both |
| A request planned before a disable or removal is ignored | both |
| Disabling or removing stops a script that is still running | both |
| A page outside the granted hosts, and a private window, get nothing | `ladybird_extensions` |

## Crates and code

| Part | Where | Role |
| --- | --- | --- |
| `elaris-webext-manifest` | `crates/elaris-webext-manifest` | What an extension is: `Manifest` (V3), `ExtensionId`, `MatchPattern`, `ApiPermission`, `ResourcePath`. Pure; no filesystem or engine. |
| `elaris-extensions` | `crates/elaris-extensions` | Browser-side runtime: `ExtensionPackage` (the only file reader), `Grants`, `Registry` with generations, `injection::plan`, `Controller`, persistence. Defines the `Engine` trait it needs. |
| Ladybird adapter | `src/ladybird/extensions.rs`, `src/ladybird/bridge/` | `LadybirdEngine` implements `Engine` over live views; FFI wrappers for `elaris_ladybird_extension_run` and `_revoke`. |
| Renderer world code | `bridge/src/extensions/extension_worlds.{h,cpp}` | Creates, runs and revokes extension worlds inside WebContent. Elaris's own C++, built into the renderer target. |
| Engine patch | `bridge/patches/extension-worlds.patch` | Seven lines in `Services/WebContent/ConnectionFromClient.cpp` that route the `elaris-extension` request to the world code. |

## How a script runs

```text
 Elaris process                                     WebContent (renderer)
 ───────────────                                    ─────────────────────
 Registry ── enabled? granted host? private?
   │         match pattern? exclude?
   ▼
 injection::plan ── reads script files through
   │                ExtensionPackage (containment checks)
   ▼
 LadybirdEngine ── {"op":"run", extension, generation, ──►  handle_request
                    url, scripts:[{name,source}]}            ├ id well-formed, size limits
   (page debug channel, Hub-free)                            ├ generation ≥ revocation floor
                                                             ├ active top-level document?
                                                             ├ still at the planned URL?
                                                             └ find or create the world
                                                                 WrapperWorld(Extension) over
                                                                 the page's Window; run the source
```

The browser reads files and decides what applies. The renderer is handed source; it never reads extension files and never decides whether a script applies. It does re-check the document, because a navigation can land between the browser planning and the request arriving.

### The isolated world

LibWeb already separates a document's DOM objects from their JavaScript wrappers: each `WrapperWorld` has its own wrappers, so two worlds share one `Window` and one DOM tree but no JavaScript objects. The pinned Ladybird defines `WrapperWorldType::Extension` and tests building one (`Tests/LibWeb/TestWindowProxyWorld.cpp`), but nothing in production created one. `create_world()` does, with the same steps: a new realm whose global wraps the page's `Window`, a per-world `WindowProxy`, its own `Intrinsics`, and a `HostDefined` pointing at the page's principal realm. This is not page script injection; the extension's realm is not the page's realm.

### Revocation

Every enable, disable and removal advances the extension's *generation* in the registry. A disable or removal sends `revoke` with a *floor*: the first generation that may run again. The renderer drops the extension's worlds and refuses any `run` below the floor, so a request that was already in flight cannot revive it.

Dropping a world does not by itself stop JavaScript that the world's scripts left behind: a timer or listener holds a function from the dropped realm and would still be called. Each world therefore starts with a small bootstrap that wraps `addEventListener`, `setTimeout`, `setInterval` and `MutationObserver` inside the world, so that revoking removes what was registered and gates anything already queued. Not covered, and listed under limits below: promise continuations, `on*` handler properties, other observers, in-flight `fetch` callbacks.

## Security model

| Requirement | How it holds today |
| --- | --- |
| Permissions enforced in trusted processes | Grants are checked in the browser process before anything is sent. The renderer is not trusted to decide; it is only given work. |
| Websites cannot reach extension APIs | There are none yet. A content script's world is a separate realm, so page JavaScript cannot read its globals (tested). |
| Extensions cannot read each other's data | Each extension has its own world per document; nothing is shared but the DOM. No storage API exists to share. |
| Package integrity | A managed install copies the package into browser-owned storage, refusing symlinks and special files, records a SHA-256 for every file, and makes the copy read-only. Every read re-hashes the bytes it actually read, and a file added or changed afterwards is refused, as is a restore whose files no longer match. The digests live in the browser's saved state, so this does not defend against someone who can rewrite that too. Until CRX3 install exists a managed install needs the manifest `key`, which fixes the ID. |
| Local files | `file:` pages need a separate grant on top of a matching pattern (`<all_urls>` included), denied by default and revoked like a disable when withdrawn. |
| Traversal and unsafe resource loading | `ResourcePath` rejects `..`, absolute, encoded and drive-letter forms; `ExtensionPackage` then canonicalises and requires the result to be a regular file under the canonical root, so symlinks that leave the package fail. Files over 8 MiB are refused. |
| Private browsing off by default | `Grants` carries a per-extension private flag that is false until set; planning skips private views unless it is. Withdrawing it advances the generation and revokes, like a disable. |
| Sandboxing preserved | No new process, no change to the sandbox profile. World code runs in the existing sandboxed WebContent. |
| No arbitrary remote code execution through APIs | No API is exposed. Scripts are local package files read by the browser. `world: MAIN` is refused rather than approximated. |
| Never silently grant unsupported permissions | Unknown permission names fail the load. Known names Elaris does not implement are recorded and never granted (`SUPPORTED` is empty). Unsupported manifest features are reported as diagnostics. |
| Disabled or removed extensions stop | Generations and revocation floors, tested against in-flight requests and running scripts. |
| Saved state cannot widen access | Persistence stores decisions only; grants are intersected with the manifest on every load. |

### Limits and known gaps

- **The world shares the page's origin.** The extension realm is a second view of the same `Window`, and uses the page's principal realm for its settings, so it should be treated as having the page's origin (network requests from it were not tested). A distinct extension origin, an extension URL scheme and extension pages are the next milestone; they need an origin type, a `ResourceLoader` branch and a secure-context decision (see the gap analysis).
- **Revocation is best effort for what the bootstrap does not wrap.** Promise continuations already queued, `on*` properties, `IntersectionObserver`/`ResizeObserver`, and callbacks of requests already in flight can still run after a revoke. A revoke is sent to every view and each renderer process drops all of the extension's worlds, including those of documents that are no longer active. The pinned Ladybird has no back/forward cache, so a document that has been navigated away from is destroyed (`LocalTraversableNavigable.cpp`: "Without bfcache, only the active document is alive"). If it gains one, that needs a test. A hard stop needs an engine-level gate on calling into a revoked realm; that is upstream work.
- **A script can overwrite the bootstrap's wrappers.** The wrapping is cooperative: it protects against leftovers, not against a script that deliberately defeats it in its own world. Treat that as a reason to move the gate into the engine, not as a security boundary.
- **Timing.** Scripts run after the browser sees the load finish, not at `document_start`. `run_at` is honoured only as the point the browser asks, so `document_start` and `document_end` scripts run late. Shipping scripts with the navigation commit, or hooking `document_is_ready_for_scripts`, is the fix.
- **Development installs are mutable.** `Registry::install_unpacked` reads a directory the developer keeps editing, resolving and checking each path on every read; someone who can write there can change what runs. It is reported as a development install (`Extension::is_development`) and must be labelled so in any UI. Normal installs use `Registry::install_managed`.
- **Timers take functions only.** A string callback is refused in an extension world, since it would be compiled where revocation cannot reach.
- **Top frame only.** Subframes are never injected, even for `all_frames`.
- **Worlds live until the next request.** Nothing observes a document being destroyed, so worlds of documents that are no longer active are released when the next extension request reaches the renderer, or on a revoke. Until then a navigated-away document stays alive.
- **The request channel is the page debug channel.** `async_debug_request("elaris-extension", json)` is how Ladybird already pushes settings to a page, and it needed no `.ipc` change, which the patch helper cannot apply. A dedicated message in `WebContentServer.ipc` with a UI-side `may_act_for_page` check is the better shape and the one to propose upstream.
- **Document identity is the URL.** The renderer checks the active document's URL, not its cross-process document ID. Two navigations to the same URL are indistinguishable.
- **CSS is not injected**, `match_about_blank` is ignored, and `world: MAIN`, split incognito and Manifest V2 are refused. Diagnostics report the first two.
- **Tested on macOS (arm64) only.** The C++ code is portable and the Linux workflow runs the new test, but no Linux result exists yet.

## Upstream patches

One, `extension-worlds`, 7 lines added to `Services/WebContent/ConnectionFromClient.cpp`. The rest is Elaris code outside Ladybird's tree. The patch helper gained support for `Services/WebContent/*` sources. For upstreaming, the useful pieces are the extension-world creation (a production counterpart to `TestWindowProxyWorld`) and a typed IPC message in place of the debug request. Coordinate on [LadybirdBrowser/ladybird#16223](https://github.com/LadybirdBrowser/ladybird/issues/16223) first; upstream's recent world work (#17202, #17275, #17282) names extensions as its motivation and has not yet created an extension world itself.

## Running the checks

```sh
# Unit tests, no engine
cargo test --locked -p elaris-webext-manifest -p elaris-extensions

# Engine tests, after ./elaris cpp-configure (see bridge/README.md)
ninja -C build/cpp-ladybird elaris_ladybird_extensions WebContent
ctest --test-dir build/cpp-ladybird --output-on-failure -R elaris_ladybird_extensions

# Full stack: Rust runtime, bridge and Ladybird against the demo extension
prefix="$PWD/vendor/ladybird/Build/release/vcpkg_installed/arm64-osx-dynamic"
ELARIS_LADYBIRD_LIB_DIR="$PWD/build/cpp-ladybird/lib" DYLD_LIBRARY_PATH="$PWD/build/cpp-ladybird/lib:$prefix/lib" \
  cargo run --locked --features ladybird-bridge --example ladybird_extensions -- \
  "$PWD/vendor/ladybird/Base/res" "$PWD/build/ext-demo-profile" "$PWD/examples/extensions/content-script-demo"
```

The demo extension is `examples/extensions/content-script-demo`.
