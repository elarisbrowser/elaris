# Extension service workers

Status: **experimental, implemented, and not reachable from the browser UI** (milestone 4). A Manifest V3 `background.service_worker` runs as a real `ServiceWorkerGlobalScope` in a process of its own, takes lifecycle events from the browser process, and is killed on disable or removal. There is no `chrome.*` API yet, so no real extension (and none of the four password managers) runs; see the [roadmap](roadmap.md).

## What exists

| Part | Where | Checked by |
| --- | --- | --- |
| `background.service_worker` and `type: module` in the manifest; `page` and `scripts` reported as unsupported | `crates/elaris-webext-manifest` | unit tests |
| The worker, hosted by upstream's worker machinery: a thread of a WebContent process launched for it alone, no owner, `ServiceWorkerGlobalScope` | `bridge/patches/extension-worker-host.patch`, `extension-workers.patch` | `elaris_ladybird_extension_workers` (C++), `ladybird_extension_workers` (Rust) |
| The interfaces a service worker global exposes (`fetch`, `importScripts`, timers, ...): generated, because the pinned engine has no exposure set for it | `bridge/tools/generate_service_worker_bindings.py` | same |
| Package loading over the worker's own connection; the browser resolves the asking origin from the settings it built when it started the worker | `extension-workers.patch`, `extension-ipc.patch` | same: the provider sees `chrome-extension://<id>` as initiator for the script, `importScripts`, ES module imports and `fetch` |
| The browser-held record: extension, generation, process, state, start count; registration persists across idle stops | `bridge/src/extensions/background_workers.cpp` | C++ and Rust tests |
| Typed events (`install`, `activate`): the browser sends a kind it defines, the worker turns it into the event of its global and refuses any other kind; answers come back under the browser's id and unknown, stale or repeated ids are ignored | same, `Services/WebContent/Worker/ConnectionFromClient.cpp` | same |
| Idle stop (default 30 s), event timeout (default 300 s, ends the worker), wake-up by an event, limits changeable at runtime | same | same |
| Revocation: disable, removal and a withdrawn grant kill the process, even in a script that never returns; the extension's floor refuses any older generation; no event or start restarts it | same, `Controller` | same |
| `Controller::start_background`, `Engine::start_worker`, `Engine::send_worker_event` | `crates/elaris-extensions` | unit tests with a recording engine |
| Two demo extensions: a module worker that imports from its package, and a classic worker that spins forever once activated | `examples/extensions/worker-demo`, `worker-other-demo` | the Rust example, in the macOS and Linux bridge workflows |

## Security model

- **One trusted record.** The browser process creates the worker's origin and environment ID from the script URL it was asked to start, which must be a file of the extension's own package. Nothing the worker says changes its identity.
- **No registration the web can reach.** Upstream's `Registration`/`Job` machinery is not used, so no page can register a `chrome-extension:` worker; `navigator.serviceWorker` stays behind its experimental flag.
- **Package files come from the browser process**, which answers a worker only if the process is pinned to that extension, and applies the same policy as for pages (extensions get nothing of each other's; the `extension_pages` policy is the script policy, so a remote `import` is blocked).
- **Always the normal profile.** A worker never runs in a private session.
- **Revocation is a kill**, not a request. The LibJS gate from milestone 1 is not relied on.
- **Hostile worker IPC.** The worker can only send a request for a package file (the environment is resolved by the browser) and an answer to an event id; both are checked against the browser's record.

## Limits, stated plainly

- **Not wired into the app.** The browser UI does not start workers; `Controller::start_background` is called by the tests.
- **No `chrome.*`.** A worker can use the web platform and talk to the package, nothing else. No `chrome.runtime`, alarms, storage, tabs or messaging, so events carry no payload.
- **No `ExtendableEvent` or `waitUntil`**: the pinned engine has no such event for this worker, so `install` and `activate` are plain events, treated as finished when they are dispatched. A handler's promise is not waited for.
- **A restart waits.** Replacing a running worker closes the old process first and starts the new one 100 ms later; starting in the same turn did not come up. The cause was not found.
- **Event timeout is untested**: no demo worker fails to answer an event it received. The idle and revocation kills are tested.
- **Retained worlds** of a revoked worker are not a concern for the process (it is gone), but the browser keeps the agent record until the client closes.
- **Tested on macOS arm64 only** locally; Linux runs in CI. Windows is not built.
- **The generator script is a stopgap.** Ladybird 2026.50.0 still has the `TODO()` for the service worker exposure set; upstream HEAD has it. The patches will need rework when the pin moves, because upstream moved its service worker objects to Rust.
