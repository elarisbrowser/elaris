# Passwords

Elaris saves logins, offers them on the site they came from and fills them when the person chooses one. Logins stay on
the device, in an encrypted file per profile. Settings → Passwords lists, reveals, copies, edits and deletes them.

## How it works

| Layer | Where | Role |
| --- | --- | --- |
| Engine patches | `bridge/patches/password-forms*.patch`, an entry in `accessibility-text-selection-ipc.patch` | Report a login form submitted with a password and a focused login field, and fill the focused form or else the first login form. Documented in `bridge/README.md`. |
| Bridge hooks | `bridge/src/password_forms.{h,cpp}` | `Elaris::PasswordForms` installs the hooks on a view, drops everything for a private view and wipes its copy of a submitted login once the host has it. |
| C ABI | `bridge/include/elaris_ladybird.h` | Events `ELARIS_LADYBIRD_LOGIN_SUBMITTED` (49) and `ELARIS_LADYBIRD_LOGIN_FIELD` (50), and the call `elaris_ladybird_fill_login`. |
| Engine types | `src/engine_api/passwords.rs`, `src/ladybird/passwords.rs` | The submitted login and login field as the app sees them, and the parsing of the bridge's parts. Always compiled. |
| Model | `src/passwords.rs`, `src/passwords/{secret,vault,crypto}.rs` | `Secret` (zeroized, prints `[redacted]`), the vault and its save/update decisions, and the file envelope. No UI or engine code. |
| Service | `src/password_service.rs` | One per profile, on its own thread. Holds the decrypted vault in memory and writes the file. |
| App logic | `src/app/passwords.rs` | Offers, the fill menu and the Settings actions, per window. |
| UI | `src/ui/passwords/{mod,offer,fill_menu}.rs`, `src/ui/internal/settings/passwords.rs` | The key button in the address bar, the save/update popover, the fill menu and the Settings page. |
| macOS gate | `src/platform/local_auth.rs`, `src/platform/macos/local_auth.rs` | Asks for the device owner (Touch ID or password) before a password is shown. |
| Clear browsing data | `src/app/clear_data.rs` | The kind `Passwords`: off by default and never cleared on quit. |

## Rules

- A login is offered only on the exact origin it was saved from (scheme, host and port), and only in a top-level document.
- Private windows never save, fill or show the key button, popover or menu. The bridge and the app both enforce it.
- Nothing is filled on page load. The fill menu is non-modal and sits under the focused login field; a fill happens
  only when a login is chosen, and the engine refuses it if the focused document changed origin since.
- A login chosen from the key button's menu, with no login field focused, goes into the page's first login form: the
  first `<form>` with a password input. The focus stays where it was.
- A form with several password fields, such as a change-password form, saves the password from a filled-in field
  marked `autocomplete="new-password"`, or else from the last password field with a value. A fill goes into the first
  password field.
- Deleting a saved login shows a toast whose Undo puts it back. Only the toast keeps the deleted login, until it goes.
- Each profile has its own vault and its own "Never saved" list.
- A submit with the same username and password shows nothing; the same username with a new password offers Update.
- Quitting waits for a pending write for at most 30 s.

## The vault file

`passwords.bin` in the profile directory, mode 0600, written atomically.

| Bytes | Content |
| --- | --- |
| 4 | Magic `ELPW` |
| 1 | Version, `1` |
| 24 | Random nonce |
| rest | XChaCha20-Poly1305 ciphertext and tag |

The 5-byte header is the associated data, so a changed header fails to open.

The 32-byte key is random and lives in the system credential store, never next to the file: service
`org.elarisbrowser.Elaris.passwords.<profile raw id>`, account `vault-key`. Without a persistent store (a headless run,
`RUNE_CREDENTIALS=memory`) saving is off and Settings says why; there is no plaintext fallback. A file that cannot be
read (missing or wrong key, corrupt, newer version) is reported as unavailable and is never overwritten.

## Known limits

- A login sent only by `fetch` or XHR, with no `submit` event, is not saved. Nor is one sent by `form.submit()`,
  which fires no `submit` event.
- Logins inside cross-origin frames are not saved or filled.
- HTTP authentication dialogs are not handled.
- There is no import, password generation, leak check or sync.
- The fill menu does not follow the page when it scrolls.
- The engine keeps its own copies of a password while a page holds it; they are not wiped.
- On a page with several login forms, the key button's menu fills the first one unless a login field has the focus.
- There is no in-app reset. When the vault file can't be read, the way back is to quit Elaris and move `passwords.bin`
  out of the profile directory; Elaris then starts a new, empty vault, and the logins in the old file stay unreadable.
- The vault opens on the first `http` or `https` page a window visits, so the system keyring can ask to be unlocked
  then, before any password is needed.

## Verification

- Automated: unit tests for the model, vault, envelope and service (wrong key, corrupt and newer files keep the file);
  app tests for offers and the fill menu; UI tests for the popover, menu and Settings page; the native test
  `bridge/tests/password_forms.cpp` against a loopback server. Run `./elaris check` and
  `ctest --test-dir build/cpp-ladybird --output-on-failure -R elaris_ladybird_password_forms`.
- Linux: automated checks run.
- macOS: not built and not tested, including the Touch ID gate in `src/platform/macos/local_auth.rs`.
- Manual end to end (save, update, never, fill, Settings, private window, no plaintext in `passwords.bin`, key in the
  keyring): pending.
