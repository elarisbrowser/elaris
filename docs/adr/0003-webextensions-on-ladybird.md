# ADR 0003: WebExtensions on Ladybird through isolated worlds

- Status: accepted (experimental; first milestone)
- Date: 2026-12-08

## Context

Elaris wants to run existing Chromium extensions, starting with the four password managers its users ask for, without
embedding Chromium. Ladybird has no extension support; [LadybirdBrowser/ladybird#16223](https://github.com/LadybirdBrowser/ladybird/issues/16223)
tracks it with no implementation. The [engine gap analysis](../extensions/engine-gap-analysis.md) found that LibWeb
already separates a document's JavaScript wrappers by `WrapperWorld`, with an `Extension` world type that only tests
create, and that nothing exists for custom schemes, extension pages, service workers as extension hosts, content
scripts, match patterns or request hooks.

## Decision

1. **Isolate with engine worlds, not page injection.** Content scripts run in a `WrapperWorld(Extension)` realm over the
   document's `Window`. Ladybird's own `run_javascript` and WebDriver injection run in the page's world and are not used.
2. **Split policy from execution.** The browser process decides what runs where, reads extension files and holds grants;
   the renderer receives source and re-validates the document and generation. Policy lives in two engine-independent
   crates: `elaris-webext-manifest` (what an extension is) and `elaris-extensions` (what it may do), joined to the engine
   by an `Engine` trait.
3. **Keep engine code in Elaris, patch minimally.** The world code is Elaris C++ built into the renderer target. One
   seven-line patch routes a request to it. We extended the patch helper to cover `Services/WebContent` rather than edit
   the vendored tree.
4. **Use the existing page debug channel for the first milestone.** It needs no `.ipc` change, which the patch helper
   cannot apply. A typed message with a UI-side check is the intended replacement and the upstream proposal.
5. **Revoke by generation.** Enable, disable and removal advance a generation; the renderer refuses requests below the
   newest revocation floor and drops the extension's worlds.
6. **Be explicit about what is not granted.** Unknown permissions fail a load. Known but unimplemented permissions are
   never granted. Unsupported manifest features are diagnostics. `world: MAIN` and split incognito are refused.
7. **Stay experimental and unreachable from the UI** until the origin, service worker and messaging foundations exist.

## Consequences

- The first milestone is small and verifiable against a real view, and ordinary browsing is untouched.
- It does not run any real extension. Service workers, `chrome.runtime` and an extension origin come first
  ([roadmap](../extensions/roadmap.md)).
- Worlds currently share the page's origin, revocation of leftover callbacks is cooperative (see
  [architecture](../extensions/architecture.md#limits-and-known-gaps)), and document identity is by URL. Each is a
  documented limit with a planned fix.
- The Ladybird patch set grows by one patch and one helper capability; the world-creation code is a candidate to propose
  upstream.

## Alternatives considered

- **Embed Chromium or another engine.** Rejected: the goal is to avoid it.
- **Inject content scripts into the page world.** Rejected: no isolation; page scripts could read and tamper with them.
- **Reuse WebDriver BiDi preload scripts.** Main world only, sandbox realms unimplemented, and gated on a WebDriver
  session.
- **Add an IPC message now.** Correct shape, but needed a `.ipc` patch mechanism; done in milestone 3 (see Addendum).
- **A second JavaScript runtime for extensions.** Rejected: LibJS realms already provide the isolation.

## Addendum: pages and resources (milestone 3)

- **Scheme.** `chrome-extension://<id>/`, with a tuple origin per extension and a secure-context rule, so the manifest policy's `'self'` and storage are per extension. A separate `elaris-extension` scheme was rejected for the compatibility of extension code that builds such URLs.
- **Who answers.** Only the browser process reads packages. A navigation is served by the UI's navigation loader, as `file:` is; a subresource is a typed IPC request that names the requesting document's environment ID and page. The UI process resolves the initiator from its own state, never from a renderer's claim, and Rust's `Registry::load_resource` decides. The policy is sent as a response header and enforced by LibWeb.
- **Placement.** The WebUI mechanism is generalised to a hosted extension: its pages go to one process pinned to it, which hosts nothing else. Documents of an extension are refused when site isolation is off.
- **Revocation moves into the engine**, as a gate in LibJS consulted on calls, construction and promise jobs, plus a process kill for page processes. The cooperative bootstrap is removed.
- **Rejected:** serving package files through RequestServer (it takes only HTTP(S) and would hand a renderer a way to name any file), and trusting the origin the renderer sends (a compromised renderer could claim an extension's).
- **Known gaps** are listed in [architecture](../extensions/architecture.md#limits-and-known-gaps); the main one is that extension frames inside websites are not supported.

## Addendum: background service workers (milestone 4)

Investigated against the pinned revision (`644a06c79`). Design only; the status of each part is in [service-workers](../extensions/service-workers.md).

- **Reuse upstream's worker hosting, not its registration.** A worker is a thread in a WebContent process. Upstream already starts one in a process with no page (`launch_web_content_process_without_page` + `start_worker_thread`) and the browser process keeps a `WebWorkerClient` per worker with the inside settings *it* built (origin and environment ID). A background worker takes that path with `AgentType::ServiceWorker`. Upstream's `Registration`/`Job` machinery is not used: the browser's worker record is the registration, so no page or extension page can register a `chrome-extension:` worker, and `navigator.serviceWorker` stays behind its experimental flag.
- **A worker record held by the browser process** binds extension ID, generation, origin, agent and process identity and lifecycle state. Nothing the worker says changes any of them.
- **Resource loading gets a worker path.** The page path is main-thread and keyed by `page_id`; a worker thread talks to the browser over its own `WebWorkerClient`. Two messages are appended to that endpoint, and the browser resolves the asking environment from the worker's own record.
- **Revocation is a process kill.** Disable, remove and update end the dedicated process. A restart below the revocation floor is refused by the record and by `Registry`. The LibJS gate is not relied on for workers.
- **No `ExtendableEvent` at this revision.** Lifecycle events are plain events; keep-alive is the browser's, from delivery acknowledgements and a configurable idle timeout.
- **Outcome.** Implemented as designed; see [service-workers](../extensions/service-workers.md). Two findings from building it: the pinned binding generator has no exposure set for `ServiceWorkerGlobalScope` (no `fetch` or `importScripts` on it), and neither does 2026.50.0, so Elaris generates the missing files with `bridge/tools/generate_service_worker_bindings.py`, which calls the generator's own modules and goes when the pin moves past the upstream change; and `ServiceWorkerGlobalScope` is not exported from LibWeb, so a patch exports it.
- **Rebase risk.** Upstream moved its service worker objects to Rust after this pin (about 1,700 commits). The patches touch `WorkerHost`, `WorkerGlobalScope`, `WorkerAgentManager` and two `.ipc` files, and will need rework when the pin moves.

## Addendum: `chrome.runtime` and messaging (milestone 5)

Status of each API is in [runtime-api](../extensions/runtime-api.md).

- **The browser process routes everything.** A router in the browser process owns context ids (browser-allocated, monotonic, never reused) and port ids, and stamps the sender. A renderer's identity is the connection a message arrived on; ids it names are checked against that connection. Chromium's messaging does the same in `MessageService`; the design follows its split (renderer bindings, browser router) without its code.
- **Bindings are native, not scripted.** `chrome` is built in C++ as LibJS objects and installed only into isolated worlds, extension pages and the worker's global. Nothing is injected into a page's world, and no other JS runtime is involved.
- **Receivers are pages and the worker.** Content scripts send but do not receive runtime messages, as in Chrome. A message for a sleeping worker wakes it through the existing start path, holds the channel until the script has registered listeners, then delivers.
- **No keep-alive from ports.** An open port is not a hold. Chrome extends a worker's life on some port traffic (not checked against its source here), so this is stricter and is deliberate until `chrome.runtime` messaging has its own accounting.
- **Lifecycle events are the host's.** `onInstalled` and `onStartup` come from `Controller`, which knows installs, restores at another version and browser starts; the engine only delivers them. An idle wake or grant-change restart fires neither.
- **Findings.** An isolated world's realm is not its window's principal realm, so `entry_realm()` found nothing when a content script read `location`; a fallback in `extension-workers.patch` fixes that. Extension-origin contexts cannot reach the network (an isolation-key refusal in the request server); this predates the milestone and blocks password managers' server calls.
- **Not done.** `externally_connectable`, native messaging, a host acting on `runtime.reload`, and a live comparison against Chromium (behaviour was taken from source).
