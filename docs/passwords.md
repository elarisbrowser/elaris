# Passwords

Elaris saves logins, offers them on the site they came from and fills them when the person chooses one. Logins stay on
the device, in an encrypted file per profile. Settings → Passwords lists, reveals, copies, edits and deletes them, and
can turn offering to save and fill off.

## How it works

| Layer | Where | Role |
| --- | --- | --- |
| Engine patches | `bridge/patches/password-forms*.patch`, an entry in `accessibility-text-selection-ipc.patch` | Report a login form the person submitted and a login field they focused, and fill the focused field's form or else the first login form. Documented in `bridge/README.md`. |
| Bridge hooks | `bridge/src/password_forms.{h,cpp}` | `Elaris::PasswordForms` installs the hooks on a view, drops everything for a private view before copying it, and wipes its copy of a submitted login once the host has it. |
| C ABI | `bridge/include/elaris_ladybird.h` | Events `ELARIS_LADYBIRD_LOGIN_SUBMITTED` (49) and `ELARIS_LADYBIRD_LOGIN_FIELD` (50), and the call `elaris_ladybird_fill_login`. |
| Engine types | `src/engine_api/passwords.rs`, `src/ladybird/passwords.rs` | The submitted login (with the old password of a change-password form) and login field as the app sees them, and the parsing of the bridge's parts. Always compiled. |
| Model | `src/passwords.rs`, `src/passwords/{secret,sealed,vault,crypto}.rs` | `Secret` (zeroized, prints `[redacted]`), `SealedSecret` (a password kept encrypted in memory), the vault and its save/update decisions, and the file envelope. No UI or engine code. |
| Service | `src/password_service.rs` | One per profile, on its own thread. Holds the vault in memory, locks, writes and clears the file, and answers each write with success or the reason it failed. |
| App logic | `src/app/passwords.rs`, `src/app/passwords/auth.rs` | Offers per tab, the fill menu, the Settings actions and the device owner's answers, per window. |
| UI | `src/ui/passwords/{mod,offer,fill_menu}.rs`, `src/ui/internal/settings/passwords.rs` | The key button in the address field, in mini windows and beside Peek, the save/update popover, the fill menu and the Settings page. |
| Device owner | `src/platform/local_auth.rs`, `src/platform/macos/local_auth.rs`, `src/platform/linux/pam.rs` | macOS asks with the system's prompt (Touch ID, Watch or password). Linux asks for the account password in Elaris and checks it with PAM. |
| Protected memory | `src/platform/protected_memory.rs` | The page that holds the key sealing passwords in memory: out of core dumps on Linux, locked out of swap where allowed. |
| Clear browsing data | `src/app/clear_data.rs` | The kind `Passwords`: off by default, never cleared on quit, absent in private windows. |

## Rules

- A login is offered only on the exact origin it was saved from (scheme, host and port), and only in a top-level document.
  A site that isn't `https` on the default port is named by its whole origin.
- Private windows never save, fill or show the key button, popover or menu. The bridge and the app both enforce it.
- Only what the person does counts. A submit is reported only with a user gesture behind it, so a page can't raise an
  offer with `requestSubmit()` from script. A login field reports its focus only when a click or a key focused it, or
  when it is pressed while focused, so `focus()` and `autofocus` open no menu.
- Nothing is filled on page load. The fill menu is non-modal and sits under the focused login field: a password field
  a saved password may go into, or the username field that goes with one. It takes no choice in its first 500 ms, and
  it fills only that field's form: the focused password field itself, or the password field that goes with the
  focused username field. On a plain `http` page it never opens by itself; the key button still lists the site's
  logins and says the site isn't secure.
- A login chosen from the key button's menu, with no login field focused, goes into the login form of the page's first
  password field that may take it, or into the page's login fields outside any `<form>` when that field is one. The
  focus stays where it was.
- A login goes only into fields the person can see and edit: in the view, where the pointer reaches the field's
  middle, at least 8 CSS pixels each way and at least 20 % opaque. A field off the page, clipped away, scrolled out of
  view, hidden, tiny or all but transparent takes none, so a hidden copy of the form or a decoy field before the real
  one is skipped. Nor does a password field marked `autocomplete="new-password"`, as on a sign-up form.
- The username field is the one marked `autocomplete="username"`, or else the last text, email or telephone field
  before the password field. A submit takes the last such field with a value, so an empty trap for bots between them
  doesn't hide the username. Hidden, read-only and disabled usernames are left alone; a read-only or disabled password
  field is not filled. Fields for card security codes and one-time codes are not login fields. A "show password"
  toggle that turns the field into `type=text` keeps it a login field.
- Login fields in the shadow tree of a component, as a design system's text fields keep them, count: a field with no
  form of its own belongs to the form around its component, or else to the page's fields outside any form.
- A form with several password fields is a change-password form only when it marks a filled-in field
  `autocomplete="new-password"` or has a new password typed twice. Then it saves the new password and reports the old
  one; without a username field, the old password finds the login to update, or the site's only login. Otherwise it
  is a sign-in: the field marked `current-password`, or else the first password field with a value, is the password,
  so a token or memorable word in a second password field never replaces it.
- Each tab has its own offer. It goes after five minutes, when the tab closes or submits again, when the person
  answers it, or, once its popover is closed, when the tab leaves the site. The popover has no scrim: a press on the
  page reaches the page and puts the offer behind the key button. Its Save, Update and Never take no press in the
  first 500 ms after it appears.
- Revealing, copying, editing and deleting a saved password ask the device owner first, and so do replacing one from
  an Update offer, removing them all (Clear Browsing Data, or Remove Saved Passwords when they can't be read) and, on
  macOS, filling. Saving a new login doesn't ask. One yes covers the next minute in that window. On Linux the prompt
  for the account password shows over whatever the window shows, its field takes the focus, and a page's own dialogs
  wait until it is answered, so none can take the password typed there. Where the device owner can't be checked,
  nothing is shown and nothing is replaced or removed. While one question waits, an action asked for outside Settings
  does nothing and says so.
- When Clear Browsing Data includes passwords and the device owner hasn't answered yet, its toast says the passwords go
  once they confirm, and a later toast says they were removed or left as they were.
- A revealed password hides after 30 s, when the window loses the focus, or when the page or the vault changes.
- Deleting a saved login shows a toast whose Undo puts it back, until the toast goes or the passwords are cleared.
- A write that fails, a key that can't be stored or a clear that can't remove the file shows a toast saying why. A
  failed write takes the change back, so the list shows what the file holds.
- Each profile has its own vault and its own "Never saved" list.
- A submit with the same username and password shows nothing; the same username with a new password offers Update.
- The vault opens when a login field takes the focus, a login is submitted or Settings shows saved passwords, and when
  a web page shows while a vault file exists, so the key button can offer the site's logins. Without a vault file a
  page asks nothing of the credential store.
- Quitting waits up to 30 s, once for the whole app, for pending writes of every profile.

## The vault file

`passwords.bin`, mode 0600, written atomically: beside the `profile/` directory for the default profile, in the profile
directory for the others. `passwords.lock` beside it is held while a service has the vault open, so a second Elaris
over the same profile says the passwords are in use instead of overwriting them. Leftover `.passwords-*.tmp` files are
removed when the vault opens.

| Bytes | Content |
| --- | --- |
| 4 | Magic `ELPW` |
| 1 | Version, `1` |
| 16 | Random vault id |
| 24 | Random nonce |
| rest | XChaCha20-Poly1305 ciphertext and tag |

The 21-byte header is the associated data, so a changed header fails to open. Inside, the vault is JSON with each
password as hex, so decoding never copies it to a buffer that isn't wiped.

The 32-byte key is random and lives in the system credential store, never next to the file: service
`org.elarisbrowser.Elaris.passwords.<vault id in hex>`, account `vault-key <hash of the vault file's path>`. A new
vault gets a new id and key, so two data directories never overwrite each other's key. Clearing passwords deletes the
file, its key and leftover temporary files, whether or not the vault opens; the next save starts a new vault under a
new key. Deleting a profile deletes its key.

A copy of a profile's directory opens with the original's key, since its file names the same id. The key's account
names the original's path, so clearing the copy's passwords or deleting the copy leaves the key alone, and the original
keeps opening. Its next save after a clear makes a key of its own. A data directory moved elsewhere opens as before,
but clearing it then leaves its old key in the store.

Without a persistent store (a headless run, `RUNE_CREDENTIALS=memory`) saving is off and Settings says why; there is no
plaintext fallback. A store that is locked or refuses can be tried again from Settings. A file that can't be read
(missing or wrong key, damage, a newer version) is never overwritten; Settings offers to remove it and start afresh.

In memory, saved passwords and the file key stay encrypted under a key made for the process, which lives in a page kept
out of core dumps (Linux) and locked out of swap where the system allows. A password is in the clear only while it is
compared, filled, shown, copied or written.

## Known limits

- A login sent only by `fetch` or XHR, with no `submit` event, is not saved. Nor is one sent by `form.submit()`,
  which fires no `submit` event.
- Logins inside cross-origin frames are not saved or filled.
- HTTP authentication dialogs are not handled.
- There is no import, password generation, leak check, sync or primary password.
- The fill menu does not follow the page when it scrolls.
- The key button fills only a login form in view; scroll to one first. A field covered by another box still counts as
  one the person can see.
- Return in a login field of a component's shadow tree doesn't submit the form around it, as in other browsers; the
  form's button does, and that sign-in is offered.
- The engine keeps its own copies of a password while a page holds it; they are not wiped.
- Any program running as the same user while the keyring is unlocked can read the key from the Secret Service or the
  Keychain prompt-free, and with it decrypt `passwords.bin`. Only a primary password would prevent that.
- An older copy of `passwords.bin` restored over the current one opens without warning while its key exists.
- Filling on Linux doesn't ask the device owner, since that would mean typing the account password for each fill.
- PAM checks with the `elaris` service when the system has one, else with `password-auth` (Fedora, RHEL), which asks
  for the password alone, else with `login`. Where `login` tries a fingerprint reader first (Debian and Ubuntu with
  fingerprints enrolled), the check waits for the reader to give up or for a finger. Where `libpam` is missing,
  nothing private shows on Linux.

## Verification

- Automated: unit tests for the model, sealing, vault, envelope and service (wrong key, corrupt and newer files keep
  the file; a second service is told the vault is in use; a failed write is taken back; clearing works without
  opening); app tests for offers, the fill menu, the device owner's answers and Settings; UI tests for the popover,
  menu and Settings page; the native test `bridge/tests/password_forms.cpp` against a loopback server. Run
  `./elaris check` and `ctest --test-dir build/cpp-ladybird --output-on-failure -R elaris_ladybird_password_forms`.
- Linux: automated checks run.
- macOS: not built and not tested, including the Touch ID gate in `src/platform/macos/local_auth.rs`.
- Manual end to end (save, update, never, fill, Settings, private window, no plaintext in `passwords.bin`, key in the
  keyring, the PAM prompt): pending.
