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
- **Add an IPC message now.** Correct shape, but needs a `.ipc` patch mechanism or a vendored-tree edit; deferred.
- **A second JavaScript runtime for extensions.** Rejected: LibJS realms already provide the isolation.
