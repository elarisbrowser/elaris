# `web_accessible_resources.use_dynamic_url`

An entry with `"use_dynamic_url": true` is reachable by web pages only through a per-load **dynamic host** (a UUID), never through the extension's permanent ID. The permanent ID, storage and grants are unaffected. Behaviour was recorded from Chromium 159 (`tools/extension-compat/dynamic_url_probe.py`, baseline `dynamic-url-probe/chromium-159.json`).

## Rules

| Case | Result |
|---|---|
| `chrome.runtime.getURL(path)`, path in a dynamic entry | dynamic host |
| `getURL` for anything else | permanent ID |
| Web page loads a dynamic resource | allowed through the dynamic host only; the permanent ID is blocked |
| The dynamic host serving an ordinary web-accessible resource | allowed |
| Private (not web-accessible) files | blocked through either name |
| Extension pages | keep the permanent-ID origin |
| Top-level navigation to a dynamic host | canonicalised to the permanent ID (`Registry::permanent_url`) |

## Lifetime

A host is minted per generation. Enable, disable, reload, grant withdrawal and restart each allocate a new generation, so the host changes. It is never persisted. A stale host resolves to nothing.

## Known gap

HTML and SVG documents are **refused** at a dynamic host (`Refusal::DynamicDocument`): the engine derives a document's origin from its URL host, so a document there would get a different origin from the extension's. Sub-resources (scripts, images, styles) work. Bitwarden's iframe overlays are therefore blocked until the engine canonicalises dynamic hosts on navigation.

Not observed in Chromium (headless limits): regeneration on reload/restart, and a dynamic-host page's own report.

## Engine delivery

Rust owns every decision. The engine gets the host and patterns through the context environment (`elaris_ladybird_extension_set_environment`), used only by `runtime.getURL` in `chrome_api.cpp`. Removal: when upstream ships equivalent behaviour, delete the environment's `dynamic` member and the `getURL` branch.
