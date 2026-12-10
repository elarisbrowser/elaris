# `chrome.tabs`, `chrome.windows` and the browser lifecycle (experimental)

Off unless `ELARIS_EXPERIMENTAL_EXTENSIONS` is set (any value but empty or `0`; read directly, so release builds honour it). There is no install UI yet: set `ELARIS_EXTENSION_DIRS` to a path list of unpacked extensions to install and enable at startup (development grants everything requested). Installed extensions persist in the profile (`extensions.json`, `extension-storage/`).

## Where each part lives

| Part | Where | Notes |
|---|---|---|
| Policy | `elaris-extensions::browser` (`BrowserApi`, `ActiveTab`, `BrowserHost`) | No tab data of its own; unit-tested against a stand-in host |
| Engine binding | `chrome_api.cpp` (`make_host_api`) | Forwards arguments only; checks nothing |
| Channel | the existing storage request path, `"op":"host"` | No IPC patch change. The router stamps `trusted` (false for content scripts) |
| Tabs/windows data | `src/browser_extensions/state.rs` | Windows publish snapshots; the engine thread reads them |
| Lifecycle | `src/engine/runtime/extensions.rs` | Load, workers, content scripts, `runtime.reload`, tidy-up |

## What an extension may see and do

| Rule | Behaviour |
|---|---|
| Namespace | `chrome.tabs` / `chrome.windows` exist in an extension's own contexts, never a content script, with no permission needed (as in Chromium); absent unless the browser host is attached |
| `url`, `title`, `favIconUrl`, `pendingUrl` | Only with `tabs`, a host permission matching the tab, or an `activeTab` grant. Filtering on `url`/`title` without access matches nothing, so it leaks nothing |
| Private tabs/windows | Do not exist for an extension not allowed in private browsing (`get` says "No tab with id") |
| `activeTab` | `Controller::grant_active_tab` (the future action click); ends on leaving the origin, tab close, or the extension ending |
| Destinations | `http(s)`, `about:blank`, `file:` with file access, and the extension's own pages (relative URLs resolve there). `javascript:`, `data:`, `chrome:`, other extensions refused |
| "Current" window | In a background context, the last focused window |

## Implemented

`tabs`: `query`, `get`, `create`, `update`, `remove`, `reload`; `windows`: `get`, `getAll`, `getLastFocused`, `create`, `update`, `remove`, with the constants. Not provided (absent, never stubbed): `tabs.getCurrent`, `sendMessage`, `captureVisibleTab`, `duplicate`, `move`, `goBack`/`goForward`, groups, and every event (`onCreated`, `onUpdated`, `onActivated`, `onRemoved`, `windows.on*`).

The browser host refuses, by name: pinned or indexed `tabs.create`, `pinned`/`highlighted` in `update`, making a tab inactive, and all of `windows.create`/`update`/`remove` (the process has no window-management path from the engine thread yet). Window bounds, state, type and always-on-top are omitted until the browser can report actual values; they are not filled with placeholders.

## What was and was not compared with Chromium

Namespace without permission, field redaction by `tabs`/host access, and private-window invisibility follow Chromium's documented behaviour; they were **not** probed against a Chromium binary (headless Chromium cannot make real windows). Error messages are Elaris's own ("Invalid arguments.", "No tab with id: N"), not Chromium's argument-validation text.

## Lifecycle

Startup restores the registry, starts each enabled extension's worker and delivers `onStartup`/`onInstalled` once. A view committing a URL records it; when it finishes loading, content scripts for that document run (`document_idle` only: the engine has no earlier hook). `chrome.runtime.reload()` (previously dropped) now disables and re-enables the extension under a new generation, so the dynamic host and worker are new. Closing a view drops its `activeTab` grants.

## Replacing it

The host channel is the storage channel with `op: host`; if upstream ships `chrome.tabs`/`chrome.windows`, delete `make_host_api` and `host_methods` in `chrome_api.cpp` and keep `elaris-extensions::browser` (the policy has no engine dependency).
