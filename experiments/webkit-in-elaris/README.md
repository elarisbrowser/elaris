# WebKit inside Elaris (macOS experiment)

```sh
ELARIS_DATA_DIR="$(mktemp -d)" ELARIS_WEBKIT_EXPERIMENT=1 ./elaris run --ui
```

The scratch directory keeps this out of your regular profile. A debug-only
native WKWebView mounts in a dedicated preview tab inside the Elaris window.
It fills Elaris’s rounded page viewport, uses an ephemeral store, and loads a
bundled HTML fixture. The address bar is not
connected to WebKit. Normal tabs are unchanged when building with Ladybird.
The view hides for overlays, split view, and Compact Toolbar mode.

Try scrolling, typing in the sample field, resizing, opening the omnibox, and
switching tabs and back. Check that all four corners stay clipped, the preview
does not show About content, and a separate About tab still works. With native
Glass enabled, check that browser controls stay above the page. CI checks native
clip configuration, mounting, and document load, not visuals or physical input. This isn't a production adapter or an engine picker.

The preview keeps ordinary keys and selection inside WebKit. Click the sample
field, type a few words,
then try Shift+Arrow, Command+A, and
copy/paste. With that field focused, Command+L should focus Elaris's address
box, and Command+W should close the Elaris tab. Check copy/paste again in the
address box to confirm it no longer targets the preview. The address box
still does not navigate WebKit; engine-specific navigation remains out of scope.
