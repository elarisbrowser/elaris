# WebExtensions roadmap

What each part of the goal needs, in the order the [password manager audit](password-manager-audit.md) suggests. No API is exposed until it works: a missing API is `undefined` to the extension, never a stub that reports success.

Sizes are rough: **S** is days, **M** weeks, **L** a month or more, **XL** open-ended engine work.

## Order

| # | Work | Size | Unlocks |
| --- | --- | --- | --- |
| 1 | Extension origin, scheme and pages (**done**, experimental) | L | Everything below; popups, options, service worker |
| 2 | Service worker host and lifecycle (**done** without `chrome.*`, experimental; see [service workers](service-workers.md)) | XL | All four password managers |
| 3 | `chrome.runtime` (**done**, experimental) | L | Messaging between worker, pages and content scripts |
| 3a | Extension network access (**done**, experimental; see [network security](network-security.md)) | M | A worker's server calls; every password manager |
| 4 | `chrome.storage` (**done**, experimental, local and session only; see [storage API](storage-api.md)) | M | Vault state, worker restarts |
| 5 | `chrome.tabs` and `chrome.windows` (experimental supported subset: methods, events and trusted window IDs; window creation, geometry and several methods remain unavailable; see [tabs-windows.md](tabs-windows.md)) | M | Autofill, popup flows |
| 6 | Content scripts complete (`run_at`, frames, CSS, `world: MAIN`) and `chrome.scripting` | L | Autofill, WebAuthn hooks |
| 7 | `chrome.action`, popups, options pages (**partial**, experimental; toolbar state and anchored popup views work, popup content sizing is bounded and observed, `openPopup()` is limited to a recent trusted action click, and native UI validation plus the actual Bitwarden browser run remain; see [actions and options](actions-options.md)) | M | The toolbar UI of every manager |
| 8 | `chrome.webNavigation`, `chrome.alarms`, `chrome.permissions` | M | Multi-frame autofill, locking |
| 9 | `chrome.webRequest` (including blocking `onAuthRequired`) | L | Bitwarden, Proton, 1Password |
| 10 | `chrome.offscreen` | S–M | Clipboard from the worker |
| 11 | Native messaging | L | Apple Passwords (required), 1Password |
| 12 | `chrome.declarativeNetRequest` | M–L | uBlock-style blockers; 1Password's one static ruleset |
| 13 | CRX3 install and updates | M | Packaged installs |
| 14 | Chrome Web Store integration | M plus policy | One-click installs |
| 15 | Firefox WebExtensions compatibility | L | `browser.*`, MV2 background pages |

## Foundations the later items share

**Extension origin and pages (1), done.** Built as described below, with `chrome-extension://`; see [architecture](architecture.md) for what it covers and its limits. The original plan: Choose a scheme (`chrome-extension://<id>/` for compatibility; a separate `elaris-extension` scheme is cleaner for the engine). It needs four things in Ladybird: a `ResourceLoader` branch that serves package files in-process (RequestServer accepts only `http(s)`), an origin decision (tuple origin keyed by ID, not opaque), a secure-context exemption in `LibWebCommon/SecureContexts`, and a per-extension resource store modelled on `WebView::WebUI::page_for_host`. Extension pages should be placed in a process of their own using the `hosted_web_ui` mechanism generalised to a hosted-extension key (`CanonicalNavigable` placement, `WebContentClient::note_hosted_document`). Add `web_accessible_resources` enforcement here, and manifest CSP (`extension_pages`). The existing `window.ladybird` WebUI channel is main-world and must not be reused.

**A typed request channel, done.** Replace the debug-channel request with messages in `WebContentServer.ipc` / `WebContentClient.ipc`, each checked on the UI side with the `may_act_for_page` pattern, and carry the cross-process document ID rather than the URL. Do this before adding any message that carries data from a renderer to the browser, because that direction is where an untrusted renderer must be assumed.

**An engine gate on revoked realms, done.** Move revocation from the cooperative bootstrap to the engine, so a call into a revoked realm fails. Propose upstream with the extension-world creation.

## API by API

### Extension service workers (2)

**Done in milestone 4** as far as hosting, events and lifecycle go; what is left is `chrome.*` (items 3 onward) and wiring it into the app. The text below is the original plan. Largest and riskiest item; all four managers are MV3 service workers (1Password as an ES module). The engine has the service-worker Web API and job code but never allocates a `ServiceWorkerGlobalScope` (`Services/WebContent/Worker/WorkerHost.cpp`), the worker IPC asserts only shared and dedicated agents (`Worker/ConnectionFromClient.cpp`), and no event is ever dispatched into a worker. Needed: a worker global in an extension world with a `chrome.*` surface, registration at the extension origin outside the web's registration rules, an event source (install, alarms, messages, port connections, webRequest), idle stop and wake with a keep-alive policy, and ES module workers. An MV2-style hidden background page would avoid most of this but none of the four ships one on Chrome. Start by running a worker in a dedicated process via `WorkerAgentManager`.

### `chrome.runtime` (3)

**Done in milestone 5** except `externally_connectable`/`onMessageExternal`, native messaging and a host that acts on `runtime.reload`; see [runtime-api](runtime-api.md). The text below is the original plan. `sendMessage`/`onMessage`, `connect`/`Port`, `getURL`, `getManifest`, `id`, `lastError`, `reload`, `onInstalled`, `onStartup`, `getContexts`, later `onMessageExternal` with `externally_connectable`. Messaging crosses processes (worker ↔ page ↔ content script), so every message is routed by the browser process, which stamps the sender (extension, tab, frame, document) itself. Never trust a sender ID supplied by the renderer. `externally_connectable` is a web-to-extension surface and needs its own review; Proton's published manifest and source differ here.

### `chrome.storage` (4)

`local` and `session` first (session must survive worker restarts but not the browser), then `managed` (enterprise policy; Bitwarden and 1Password read it) and `sync` (iCloud Passwords). Browser-process store keyed by extension ID with quotas, change events, and removal on uninstall. Isolation between extensions is the point; keep it out of page storage.

### `chrome.tabs`, `chrome.windows` (5)

Map tab IDs to Elaris tabs, with `query`, `get`, `create`, `update`, `remove`, `sendMessage`, events, `captureVisibleTab`. Needs a stable numeric tab and window ID and a gate on the `tabs` permission and host access: iCloud Passwords calls `tabs.query` without declaring `tabs`, so behave like Chrome (URL and title fields only with `tabs` or host access) rather than the manifest alone. Private tabs stay invisible to extensions without the private grant.

### `chrome.scripting` and content scripts (6)

Static content scripts exist. Missing: real `run_at` timing (ship scripts with the navigation commit or hook `document_is_ready_for_scripts`), `all_frames` and subframes (and `match_about_blank`), CSS injection, `world: MAIN` and `scripting.executeScript({ world })`, `registerContentScripts`, `insertCSS`. `world: MAIN` is required by 1Password and Proton for WebAuthn and is exactly page-script injection; it should be a separate, explicit capability with its own grant and tests, never the default. Also `chrome.dom.openOrClosedShadowRoot` (Bitwarden, 1Password), which needs an engine accessor for closed shadow roots in the extension world.

### `chrome.action`, popups, options pages (7)

**Milestone 7B is partial.** The experimental toolbar has install-name/icon rows, persistent pinning, global/per-tab action state, `onClicked`, activeTab grants from real toolbar gestures, and a dedicated short-lived extension popup view in an Elaris anchored overlay. `openPopup()` has a trusted deferred handoff tied to the click's window and active tab, but is not available from other activation sources. Remaining: isolated native open/close/focus/GPU testing and the original Bitwarden package's actual Elaris-browser popup/options/network run. The bridge now measures popup document changes and resizes within fixed 320×120–800×600 CSS-pixel bounds; see [actions and options](actions-options.md). This item is not end-to-end complete. Later work includes `commands` and `_execute_action`.

### `chrome.webNavigation`, `chrome.alarms`, `chrome.permissions` (8)

`webNavigation`: `getFrame`, `getAllFrames`, `onCommitted`, `onCompleted`, `onBeforeNavigate`, `onHistoryStateUpdated`; the canonical document and frame state in `LibWebView` already tracks what is needed. `alarms`: a browser-process scheduler that wakes the worker; clamp the period like Chrome. `permissions`: `request`, `contains`, `remove`, `onAdded`, `onRemoved` with a real prompt, backed by `Grants`. Optional permissions are the mechanism by which Bitwarden and Proton obtain `nativeMessaging` and `privacy`.

### `chrome.webRequest` (9)

Used for observation (`onBeforeRequest`, `onCompleted`, `onErrorOccurred`, `onBeforeRedirect`) and for `onAuthRequired` with `blocking`/`asyncBlocking`, which requires the engine to hold a request while an extension answers. Ladybird's only request hook is block-only (`ResourceLoader` calling `ContentBlocker::is_filtered`), with no redirect, header rewrite or hold. Needs a request-hook layer in `ResourceLoader`/RequestServer, with the browser process mediating and a timeout so a dead worker cannot hang loads. Private-browsing requests only to extensions with the grant.

### `chrome.declarativeNetRequest` (12)

None of the four managers calls the API; 1Password ships one static ruleset and requests `declarativeNetRequestWithHostAccess`. It matters for content blockers. The built-in adblock engine (`ContentBlocker`) already evaluates network rules and cosmetic CSS, so static rulesets can plausibly be compiled into it, with dynamic and session rules and `modifyHeaders`/`redirect` actions needing the same request-hook layer as `webRequest`.

### `chrome.offscreen` (10)

Used by Bitwarden and Proton only, for clipboard writes. An offscreen document is a hidden extension page with a declared reason. Cheap once extension pages exist; a native clipboard bridge could replace it.

### Native messaging (11)

Required by Apple Passwords (host `com.apple.passwordmanager`) and 1Password; optional for Bitwarden (`com.8bit.bitwarden`) and Proton. Needs host manifest lookup per platform (Chrome-style `NativeMessagingHosts` directories and `allowed_origins`), spawning the host as a child process with stdio framing, the `nativeMessaging` permission, and a user-visible grant. This is a path to arbitrary local code execution, so: only hosts whose manifest names the extension ID, no shell, no path from the extension, and never in private windows without the grant. Whether Elaris can use Apple's helper at all was not tested and is Apple's decision.

### Signed CRX3 installation and updates (13)

CRX3 is a header (magic `Cr24`, version, protobuf with RSA/ECDSA signatures over the zip) plus a zip. Verify signatures, derive the ID from the signing key (the same SHA-256-to-`a`–`p` derivation `ExtensionId::from_public_key` already implements), reject unsigned or mismatched packages, unpack into a per-extension directory (reusing `ExtensionPackage` unchanged), and implement update checks against an `update_url` with version comparison and an atomic swap.

### Chrome Web Store (14)

Not a browser feature. The store's update endpoint served CRX3 files for all four managers in the audit, but whether it serves non-Chrome clients as a matter of policy was not checked, and its terms need review before Elaris depends on it. Treat as distribution work after CRX3.

### Firefox WebExtensions compatibility (15)

`browser.*` with promises (the `webextension-polyfill` pattern covers most of it), MV2 background pages, `browser_specific_settings`, `moz-extension` URLs, and a handful of Firefox-only APIs. The manifest crate already models `ManifestVersion` so V2 is an extension, not a rewrite. Firefox's own implementation is MPL-2.0 and Chromium's BSD-3-Clause; use them for design only and write against the W3C WebExtensions drafts and public documentation.

## Not scheduled

Side panel, `declarativeContent` (iCloud only; replace with `action` plus content checks), `devtools.panels`, `privacy.services` (needs a policy surface; used by iCloud, optionally by two others), `notifications`, `contextMenus`, `idle`, `management.getSelf`, `downloads`. Each is a small API once the foundations exist.
