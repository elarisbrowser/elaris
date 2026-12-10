# Extension actions, popups and options pages

Experimental extensions are off unless `ELARIS_EXPERIMENTAL_EXTENSIONS` is set. Unpacked packages are installed from `ELARIS_EXTENSION_DIRS` at startup.

When enabled, Elaris shows an **Extensions** control in the browser toolbar. It lists the enabled extensions that declare `action.default_popup` or an options page. Choosing an action popup opens it in a compact Elaris window; choosing options opens the page in a regular tab. The extension's own CSP and resource access rules still apply. Extensions not granted private browsing are hidden from the menu in private windows.

Manifest V3 `action.default_title` and `action.default_popup` are parsed, as are `options_ui.page` and `options_page` (the `options_ui` form takes precedence). Paths are validated as package-relative resource paths.

This is the first browser UI path for extension pages, not the full `chrome.action` API. Dynamic action icons and titles, badge text and colours, action events, context menus, and action enable/disable state are not implemented. There is no extension install or management UI; development packages come from `ELARIS_EXTENSION_DIRS`.
