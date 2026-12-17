# macOS WebKit experiment

A standalone AppKit/WKWebView probe. It uses macOS system WebKit and does not
build or change Elaris, Ladybird, release packaging, or existing profiles.
Every launch uses a nonpersistent website data store.

```sh
swiftc -swift-version 5 -parse-as-library experiments/webkit/Probe.swift -o /tmp/elaris-webkit-probe
/tmp/elaris-webkit-probe https://example.com
# Or run the offline smoke test:
/tmp/elaris-webkit-probe --smoke
```

The smoke test checks a native view hosting a real HTML document, JavaScript
reading it, back/forward navigation, view reattachment, and basic cookie-store
separation. It does not establish full profile or private browsing isolation.

**Integration question:** Elaris's existing engine backend is driven by an owner
thread and renders to targets supplied by the shell. WKWebView is instead a
main-thread AppKit view. The next incremental experiment would mount it in a
separate, opt-in Elaris tab, routing URL/title/back/forward events through a
main-thread adapter without changing the default. Check native layer ordering,
focus, resizing and scrolling before any engine picker. This probe does not
implement permissions, downloads, extensions, popups, split views or release
support.
