# WebKit inside Elaris (macOS experiment)

```sh
ELARIS_DATA_DIR="$(mktemp -d)" ELARIS_WEBKIT_EXPERIMENT=1 ./elaris run --ui
```

A debug-only WebKit view opens in a dedicated, rounded preview tab with a
scratch Elaris profile and an ephemeral WebKit store. Command+L opens the
address bar: enter an HTTP(S) URL. Back, Forward, and Reload operate on the
active tab’s engine. Normal tabs still use Ladybird. The live page stays
under browser popovers. The preview still hides in unsupported views such
as Compact Toolbar customization and Peek.

Compare against a real Ladybird pane (do not use `--ui`):

```sh
ELARIS_DATA_DIR="$(mktemp -d)" ELARIS_WEBKIT_EXPERIMENT=1 \
  ELARIS_WEBKIT_URL=https://example.org/ \
  ELARIS_WEBKIT_COMPARE_URL=https://example.com/ ./elaris run
```

Click each pane and use the address bar and Back/Forward. A successful mixed
render logs `Ladybird and WebKit both presented a split pane` once. Try
Shift+Arrow, Command+A, and copy/paste in the preview; Command+L should return
keyboard focus to the address bar.

This is not an engine picker or production integration. WebKit Find, downloads,
site controls, extensions, and production profile integration are out of scope.
