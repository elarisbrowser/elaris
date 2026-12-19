# Password manager (core) — design

Approved 2026-12-18. Scope: the core of a Chrome-style password manager. Import, password generation, leak checks and
sync are out of this round.

## Why

Elaris should remember the logins people use, so it can be an everyday browser without a third-party extension.

## What the person sees

- **Save.** After a login form with a password field is submitted, a card drops from the address bar: "Save password
  for github.com?" with the username (editable), Save, Never for this site, and dismiss. If the site already has that
  username with a different password, the card asks "Update password?" instead. A login that matches what is saved
  shows nothing.
- **Fill.** Focusing a username or password field on a site with saved logins opens a small dropdown under the field
  listing its accounts (username, masked password). Choosing one fills username and password. A key icon in the
  address bar on such sites opens the same list.
- **Settings → Passwords.** A searchable list of site, username, masked password. Each entry can be revealed, copied,
  edited and deleted. A second section lists the "Never saved" sites, each removable. On macOS, revealing or copying
  asks for Touch ID or the account password first.

## Rules

- Private windows never save or fill, and never show the card or dropdown.
- A login is offered only on the exact origin (scheme, host, port) it was saved from, and only in the top-level
  document of that origin, never in a frame from another origin.
- Nothing is filled without the person choosing it. (The proposal's "fill before you click when there is exactly one
  login" is dropped: filling on load hands the password to page scripts without any gesture. Chrome holds such values
  back from scripts until a click, which this engine has no hook for.)
- Each profile has its own passwords and "never" list.
- Passwords are encrypted at rest. The key lives in the system credential store (Keychain on macOS, Secret Service on
  Linux); the vault file sits in the profile directory. Without a working store, saving is off and Settings says why.
  No plaintext fallback.
- Clearing browsing data does not delete passwords unless a "Passwords" option is ticked (off by default).

## Goals, non-goals, anti-goals

- Goals: save on form submit, fill by choice, manage in Settings, per profile, encrypted at rest.
- Non-goals (this round): CSV import/export, generation, leak checks, sync, logins that never submit a form
  (fetch-only SPA logins without a `submit` event), HTTP basic auth dialogs, filling inside cross-origin frames.
- Anti-goals: a password reaching a page it was not saved for; a password written to disk, logs or crash reports in
  plaintext; the card appearing in private windows; any change to default `cargo run` (UI-only build must keep
  working).

## Approaches considered

| Approach | Trade-off |
| --- | --- |
| **A. Small engine patch (chosen).** Hooks in LibWeb for "login form submitted" and "login field focused", and a host command "fill this login". Carried as a build-tree patch in `bridge/patches/`, like `peek.patch`. | Native and tamper-proof against page scripts; works in every session (profiles, Spaces). Costs a patch to carry across Ladybird bumps. |
| B. Built-in WebExtension with a content script. | No engine patch, but extensions only run in the default profile's session, native messaging is stubbed out upstream, and the script shares the page's world. |
| C. Inject JS with `run_javascript` and read results through the console-eval path. | No patch, but the page cannot push "submitted" to the host, and page scripts can spoof or watch the agent. |

Approach A is the implementer's call; the person handed over the how.

## Shape of the build

- **Engine patch** (`bridge/patches/password-forms.patch`, documented in `bridge/README.md`):
  - On a trusted `submit` of a form (before the page can cancel it) containing a password input in a document whose
    origin is the top-level origin, report origin, username (the nearest preceding text/email field, or the field
    marked `autocomplete=username`) and password to the browser process.
  - On focus of such a username or password field, report its rect in view coordinates; on blur, report it gone.
  - A host command fills the focused login form's username and password fields and fires `input`/`change` events.
- **Bridge** (`bridge/src/bridge.cpp`, `elaris_ladybird.h`): two events (submitted, field focus) and one call (fill),
  following the existing event/JSON style. Secrets in events are zeroed after the host copies them.
- **Host model** (new `src/passwords/`, separated from rendering): vault (load, save, encrypt with
  XChaCha20-Poly1305, key from `elaris_ui::credentials`), lookup by origin, the never list, and the save/update decision.
  Vault I/O off the UI thread.
- **UI** (reusing Elaris components and tokens): save card (based on the existing prompt card), fill dropdown
  (alongside the form picker), key icon in the toolbar, Settings → Passwords page next to the existing settings pages.
- **Platform** (`src/platform/`): macOS reveal/copy gate via `LAContext`; Linux has none.

## Testing

- Unit tests: vault round trip, wrong key, corrupt file, origin matching, save/update/no-op decisions, never list,
  private windows refused.
- Engine: a fixture login page in `bridge/tests/` exercised by the bridge test path (submit reports, focus reports,
  fill fills).
- App: settings page and card/dropdown states in the gallery or screenshot tests.
- Manual on Linux: save, fill, update, never, delete against the fixture page and one real site. macOS untested here.

## Left to the builder

Exact field heuristics beyond the rules above, file names inside `src/passwords/`, the vault file format version
field, and gallery coverage.
