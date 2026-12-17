# WebKit inside Elaris (macOS experiment)

```sh
ELARIS_DATA_DIR="$(mktemp -d)" ELARIS_WEBKIT_EXPERIMENT=1 ./elaris run --ui
```

The scratch directory keeps this out of your regular profile. A debug-only
native WKWebView mounts in the initial New Tab of the actual Elaris window.
It uses an ephemeral store and a bundled HTML fixture. The address bar is not
connected to WebKit. Normal tabs are unchanged when building with Ladybird.
The view hides for overlays, split view, and Compact Toolbar mode.

Try scrolling, typing in the sample field, resizing, opening the omnibox, and
switching tabs and back. With native Glass enabled, check that browser controls
stay above the page. CI checks mounting and document load, not the visual
result or physical input. This isn't a production adapter or an engine picker.
