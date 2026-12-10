# Content blocking

Open **Settings → Web → Content blocking** to toggle the blocker and its bundled lists, add a
subscription by HTTP(S) URL, import a local filter list, or manage your own rules. Custom
subscriptions and imported lists are stored in Ladybird's browser profile. Elaris stores your
manual rules in `config.toml` under `[content_blocking].custom_filters`.

The manual editor accepts one rule per line. It validates the full draft with the parser bundled
in Ladybird before saving. If any non-comment line is invalid or unsupported, Elaris shows the
line and parser error and keeps the saved rules and active filters unchanged. Delete a line from
the editor to remove that rule; use **Remove** beside a custom list to remove that list.
Rules that were added or removed elsewhere while the editor was open, such as by hiding an element in
another window, are added to or removed from the draft when you save it.

## Hide an element

Press Ctrl+Shift+X (Command+Shift+X on macOS) on a web page, then click what you want gone. The
bar shows the chosen element: the arrows, or Up and Down, choose a larger or smaller one. **Hide**
or Enter hides it, and Escape or **Cancel** leaves the page as it was. The shortcut can be changed
in Settings as "Hide an element". It needs content blocking to be on.

Elaris adds one rule, such as `example.com###banner`, to your custom filters, so the element stays
hidden after a reload or restart. **Undo** in the bar removes it again, and so does deleting its
line in the editor. Ctrl+Z (Command+Z on macOS) also undoes it while the bar is open, until you type
in a field on the page. Escape closes the bar and keeps the element hidden. The rule covers the
page's own host and the hosts below it: one made on `example.com` also applies on `www.example.com`,
but one made on `www.example.com` applies to neither `example.com` nor `shop.example.com`.

In a private window the rule is kept in memory only. It applies to every open private window, never
reaches `config.toml` or normal windows, and is gone when no web page is open in a private window any
more or the web engine restarts. That includes closing the last private web tab, and opening an Elaris
page such as Settings in the only one.

An embedded frame is hidden whole, and so is a component with a shadow root. The page itself (`html`
and `body`) can't be hidden, nor can anything on a page opened by IPv6 address, which a filter can't
name. Very large or very deeply nested pages may be refused. If a site changes an element's name or
place, its rule stops matching. A page that locks scrolling behind a dialog can stay locked after
the dialog is hidden.

## Rule syntax

The bundled engine uses the Rust `adblock` parser. It supports standard Adblock Plus style network
patterns and exceptions, including domain anchors such as `||ads.example^`, exception patterns
such as `@@||ads.example/allowed^`, and parsed request-type and domain options. It also parses
cosmetic hide rules and exceptions that use `##` and `#@#`, with a subset of cosmetic actions and
procedural selectors supported by that parser.

This is not full uBlock Origin compatibility. Scriptlet injection, dynamic filtering, HTML
filtering, arbitrary uBlock directives, and other syntax the bundled parser rejects are not
supported.
Hosts-file lists are not parsed as Adblock lists. Downloaded subscriptions can contain lines the
engine skips; a local import is checked before it is added and reports the first invalid or
unsupported line.
