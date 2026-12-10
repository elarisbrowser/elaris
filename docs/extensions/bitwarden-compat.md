# Bitwarden compatibility report

Status: **experimental survey**. Bitwarden does not work in Elaris yet. This records how far an unmodified Chromium build gets and what blocks it, so the next milestones can be ordered by what unlocks it.

## Method

- Extension: `oss-dist-chrome-2026.11.0` (Bitwarden's own open-source Chrome build), unpacked unmodified.
- Loader: `examples/ladybird_extension_load.rs` against the real engine, with the profile's storage and network enforcement from milestone 6. Synthetic data only; no account, no real server.
- To read past the first blocker, the survey copy removes one manifest key and prepends a shim to `background.js` that records every `chrome.*` member the worker reaches for and does not find (`/__missing/<name>` reports). Nothing else is changed.
- Only the background worker was surveyed. The popup, content scripts, offscreen document and WASM were not exercised.

## How far it gets

| Stage | Result |
| --- | --- |
| Manifest load | **Blocked** by `web_accessible_resources[].use_dynamic_url` (rejected by the manifest parser). Removed for the survey. |
| Worker starts | Yes. `background.js` runs as a `ServiceWorkerGlobalScope`. |
| `chrome.runtime` | Used without error. |
| `chrome.storage.local` / `.session` | Used (reads, writes, session state) and answered correctly. |
| `chrome.storage.managed` | Missing (not implemented, by design). |
| Network to `api.bitwarden.com` | Refused: no host grant was given in the survey, so the request fails as designed. Not a bug; a granted run needs a local stand-in server. |
| Rest of start-up | Stops short on the missing namespaces below; the worker logs "Environment did not respond in time" and continues with defaults. |

## Missing APIs, in priority order

| Priority | API | Why it matters for Bitwarden | Roadmap row |
| --- | --- | --- | --- |
| 1 | `chrome.tabs`, `chrome.windows` (`onActivated`, `onUpdated`) — methods done, **events not** ([tabs-windows.md](tabs-windows.md)) | Knowing which page to autofill; popup flows | 5 |
| 2 | `chrome.action`, popup and options pages | The toolbar UI and vault | 7 |
| 3 | `chrome.i18n` (`getMessage`, `getUILanguage`) | Every string; cheap, no engine work | new, small |
| 4 | `chrome.alarms` | Vault timeout and sync schedule | 8 |
| 5 | `chrome.permissions` (`contains`, `onAdded`) | Optional host permissions | 8 |
| 6 | `chrome.webNavigation` (`onCommitted`, `onErrorOccurred`) | Multi-frame autofill | 8 |
| 7 | `chrome.webRequest` (`onAuthRequired`) | HTTP auth autofill | 9 |
| 8 | `chrome.contextMenus`, `chrome.idle` | Menu entries, idle lock | later |
| 9 | `chrome.storage.managed` | Enterprise policy only; returning an empty area would be a small, honest addition | later |

Engine limits seen: `use_dynamic_url` in the manifest; `ServiceWorkerGlobalScope.registration` and notifications (Bitwarden touches them); offscreen documents (row 10) and WASM were not reached, so they are unknown rather than known-working.

## Recommended order

1. Accept `use_dynamic_url` (ignore it) in the manifest parser.
2. `chrome.i18n`, then `chrome.tabs`/`windows`, then `chrome.action` with the popup. After these the popup can be surveyed.
3. `chrome.alarms` and `chrome.permissions`, then `webNavigation`.
4. Re-run this survey with a local server and a granted host to measure network behaviour, then `webRequest`.

## Not covered

Proton Pass, 1Password and Apple Passwords were never loaded; native messaging (Apple Passwords, 1Password) is untouched. Linux was not run locally.
