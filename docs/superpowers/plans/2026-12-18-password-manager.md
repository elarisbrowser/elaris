# Password Manager (core) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Elaris offers to save a password when a login form is submitted, fills a saved login when the person picks it, and lists saved logins under Settings → Passwords.

**Architecture:** A small Ladybird patch reports login-form submits and login-field focus and accepts a fill command; the bridge turns them into two events and one call. A per-profile `PasswordService` (its own thread) keeps the decrypted vault in memory and writes an XChaCha20-Poly1305 encrypted file whose key lives in the system credential store. The UI adds a key button with a save/update popover in the address bar, a fill menu under the focused field, and a settings page.

**Tech Stack:** Rust (root `elaris` crate, Elaris UI), C++ (bridge, Ladybird build-tree patches), `chacha20poly1305`, `zeroize`, `elaris_ui::credentials`.

**Spec:** `docs/superpowers/specs/2026-12-18-password-manager-design.md`

## Global Constraints

- Private windows never save, fill, show the save popover, the fill menu or the key button. Enforce in the bridge (drop events for private views, refuse fill) **and** in the app (`state.browser.private`).
- A login is offered only on the exact origin it was saved from (scheme, host, port; default ports omitted, lowercase, as `elaris_core::permissions::PermissionStore::origin` normalises), and only for a top-level document whose origin equals the top-level origin. Only `http`/`https` origins; opaque origins are never saved.
- Nothing is filled without the person choosing a login (no fill on page load).
- Each profile has its own vault and "never" list.
- No plaintext password on disk, in logs, in `Debug` output or in crash reports. Without a working credential store, saving is off and Settings says why; there is no plaintext fallback.
- Clearing browsing data keeps passwords unless the new "Passwords" kind is ticked (off by default).
- Default `cargo run` (no `ladybird-bridge` feature) must still build and run.
- Vendor sources stay untouched: Ladybird changes are build-tree patches in `bridge/patches/`, each documented in `bridge/README.md`. Rust under `vendor/ladybird/Libraries/LibWeb/Rust` cannot be patched; hook C++ only.
- Cargo manifests: dependency subtables or single-line inline tables; run `cargo metadata --locked --no-deps --format-version 1` after manifest changes (update `Cargo.lock` with `cargo update -p <crate>` first).
- UI uses `src/ui/theme.rs` tokens and Elaris UI kit components, never literal values.
- Commits: Conventional Commits, one logical group per task, ending with the `Co-Authored-By` trailer the session supplies.

Copy (exact strings):

| Where | Text |
| --- | --- |
| Save popover title | `Save password for {host}?` |
| Update popover title | `Update password for {host}?` |
| Buttons | `Save` / `Update`, `Never for this site`, `Not now` |
| Key button help | `Passwords for this site` |
| Fill menu footer item | `Manage passwords` |
| Settings category | `Passwords`, slug `passwords` |
| Settings empty state | `Saved passwords appear here.` |
| Settings unavailable | `Elaris can't save passwords on this system: {reason}` |
| Settings private window | `Saved passwords are not available in a private window.` |
| Never section title | `Never saved` |
| Clear data kind | label `Passwords`, key `passwords` |

## Review Focus

1. **A password reaches the wrong site** — a login saved on `https://a.example` must never be listed or filled on `http://a.example`, `https://a.example:8443`, `https://sub.a.example` or inside a frame; fill must refuse if the focused document changed origin after the menu opened. Tests: Task 1 `logins_match_exact_origin_only`, Task 3 `fill_refuses_other_origin` (C++), Task 6 `fill_menu_skips_other_origin`.
2. **The vault becomes unreadable and is overwritten** — a missing or wrong key, or a corrupt or newer-version file, must leave the file as it is and report `Unavailable`, never write a fresh empty vault over it. Tests: Task 2 `wrong_key_keeps_file`, `corrupt_file_keeps_file`, `newer_version_keeps_file`.
3. **Submitting the same login again nags** — an identical username and password shows nothing; the same username with a new password offers Update; an empty password or a site on the never list shows nothing. Tests: Task 1 `decide_*`.
4. **A secret leaks through `Debug` or a stray copy** — `Secret`, `SubmittedLogin` and `ViewCommand::FillLogin` must print `[redacted]`. Test: Task 1 `secret_debug_is_redacted`, Task 4 `fill_command_debug_is_redacted`.
5. **The save popover outlives its page** — a submit causes a navigation; the offer must survive that navigation in the same tab, but go away when the tab closes, the window turns out to be private, or a new offer replaces it. Tests: Task 5 `offer_survives_navigation`, `offer_drops_with_tab`.

---

## File structure

| File | Responsibility |
| --- | --- |
| `src/passwords.rs` (+ `src/passwords/`) | Module root, re-exports. No UI, no engine code. |
| `src/passwords/secret.rs` | `Secret`: zeroized, redacted string. |
| `src/passwords/vault.rs` | `Vault`, `Login`, `SaveOffer`; decisions and edits; plaintext (de)serialisation. |
| `src/passwords/crypto.rs` | File envelope: seal/open with XChaCha20-Poly1305. |
| `src/passwords/service.rs` | `PasswordService`: per-profile thread, key from credential store, load/save, status. |
| `src/engine_api/passwords.rs` | `SubmittedLogin`, `LoginField`, `LoginFieldKind` (always compiled). |
| `src/ladybird/passwords.rs` | Parse bridge parts into the types above (not feature-gated, unit-testable). |
| `bridge/patches/password-forms*.patch` | Ladybird hooks (Task 3). |
| `bridge/src/password_forms.{h,cpp}` | `Elaris::PasswordForms` hook class, like `bridge/src/passkey/passkey_prompter.*`. |
| `bridge/tests/password_forms.cpp`, `bridge/tests/login.html` | Native test with a loopback HTTP server. |
| `src/app/passwords.rs` | `AppState` methods: offers, fill menu, settings actions. |
| `src/ui/passwords/{mod,offer,fill_menu}.rs` | Key button, save popover, fill menu. |
| `src/ui/internal/settings/passwords.rs` | Settings page. |
| `src/ui/icons/key.rs` | No new file: reuse `icons::PASSKEY` (the Lunicons key). |
| `docs/passwords.md` | How it works, limits, untested platforms. |

---

### Task 1: Secret, vault model and decisions

**Files:**
- Create: `src/passwords.rs`, `src/passwords/secret.rs`, `src/passwords/vault.rs`, `src/passwords/tests.rs`
- Modify: `src/lib.rs` (add `mod passwords;`), `Cargo.toml` (add `zeroize = { workspace = true }`)

**Interfaces:**
- Produces:
  - `pub struct Secret(Zeroizing<String>)` (`pub` because the always-compiled `engine_api` types carry it); `Secret::new(String) -> Self`, `fn expose(&self) -> &str`, `fn is_empty(&self) -> bool`; derives `Clone, PartialEq, Eq`; manual `Debug` printing `Secret([redacted])`; `serde::{Serialize, Deserialize}` as a plain string (only used inside the encrypted envelope).
  - `pub(crate) struct Login { pub id: u64, pub origin: String, pub username: String, pub password: Secret, pub created_ms: i64, pub updated_ms: i64 }` (serde).
  - `pub(crate) enum SaveOffer { Nothing, Save, Update { id: u64 } }`.
  - `pub(crate) struct Vault` (serde, field `version: u32 = 1`, `logins: Vec<Login>`, `never: BTreeSet<String>`, `next_id: u64`) with:
    - `fn logins_for<'a>(&'a self, origin: &str) -> impl Iterator<Item = &'a Login>` — exact origin match, sorted by username.
    - `fn decide(&self, origin: &str, username: &str, password: &Secret) -> SaveOffer`
    - `fn save(&mut self, origin: &str, username: &str, password: Secret, now_ms: i64) -> u64` (replaces the password if origin+username exists)
    - `fn edit(&mut self, id: u64, username: &str, password: Secret, now_ms: i64) -> bool`
    - `fn delete(&mut self, id: u64) -> bool`
    - `fn never(&mut self, origin: &str)`, `fn forget_never(&mut self, origin: &str) -> bool`, `fn is_never(&self, origin: &str) -> bool`
    - `fn logins(&self) -> &[Login]`, `fn never_list(&self) -> impl Iterator<Item = &str>`
    - `fn clear(&mut self)` (all logins and the never list)
    - `fn encode(&self) -> Zeroizing<Vec<u8>>` (serde_json), `fn decode(bytes: &[u8]) -> Result<Vault, VaultError>`
  - `pub(crate) enum VaultError { Corrupt, NewerVersion(u32), Locked(String), Unavailable(String) }` with `Display`.

- [ ] **Step 1: Write the failing tests** in `src/passwords/tests.rs`:

```rust
#[test] fn secret_debug_is_redacted() { assert_eq!(format!("{:?}", Secret::new("hunter2".into())), "Secret([redacted])"); }
#[test] fn logins_match_exact_origin_only() {
    let mut v = Vault::default();
    v.save("https://a.example", "ann", Secret::new("p".into()), 1);
    for other in ["http://a.example", "https://a.example:8443", "https://sub.a.example", "https://a.example.evil"] {
        assert_eq!(v.logins_for(other).count(), 0, "{other}");
    }
    assert_eq!(v.logins_for("https://a.example").count(), 1);
}
#[test] fn decide_new_login_offers_save()          // empty vault, "ann"/"p" -> SaveOffer::Save
#[test] fn decide_identical_login_offers_nothing() // saved ann/p, submit ann/p -> Nothing
#[test] fn decide_changed_password_offers_update() // saved ann/p (id), submit ann/q -> Update { id }
#[test] fn decide_new_username_offers_save()       // saved ann/p, submit bob/p -> Save
#[test] fn decide_empty_password_offers_nothing()
#[test] fn decide_never_site_offers_nothing()      // never("https://a.example") then submit -> Nothing
#[test] fn save_existing_username_replaces_password() // save twice, one login, updated_ms bumped, created_ms kept
#[test] fn edit_and_delete_by_id()
#[test] fn encode_decode_round_trip()              // logins, never list and next_id survive
#[test] fn decode_newer_version_is_refused()       // {"version":2,...} -> Err(NewerVersion(2))
#[test] fn decode_garbage_is_corrupt()
```

- [ ] **Step 2: Run** `cargo test --locked passwords::tests` — expect compile errors (module missing).
- [ ] **Step 3: Implement** `secret.rs` and `vault.rs` to the signatures above. Ids come from `next_id` starting at 1 and never reuse.
- [ ] **Step 4: Run** `cargo test --locked passwords::tests` — expect all PASS. Run `cargo metadata --locked --no-deps --format-version 1 >/dev/null`.
- [ ] **Step 5: Commit** `feat(passwords): add the vault model and save decisions`.

---

### Task 2: Encrypted file and per-profile password service

**Files:**
- Create: `src/passwords/crypto.rs`, `src/passwords/service.rs`, `src/passwords/service_tests.rs`
- Modify: `Cargo.toml` (`chacha20poly1305 = { version = "0.10", default-features = false, features = ["alloc", "getrandom"] }`), `crates/elaris-core/src/paths.rs` (add `passwords_file: PathBuf` = `<profile or application dir>/passwords.bin`, in `resolve_with` and `for_profile_root`; fix the struct literals in the tests listed under "Paths" in `src/app/tests/*` and `src/app/transfer/tests.rs`), `src/storage/session.rs` (make `write_private_atomic` `pub(crate)` and re-export it from `src/storage.rs`), `src/profiles/shared.rs` (add `passwords: OnceLock<Arc<PasswordService>>` and `fn passwords(&self, paths: &Paths, profile: ProfileId) -> Arc<PasswordService>`), `src/app/state.rs` (no new field: reach it through `AppState::passwords(&self) -> Option<Arc<PasswordService>>`, defined in `src/app/passwords.rs`, `None` when `browser.private` or without storage)

**Interfaces:**
- Consumes: `Vault`, `Secret`, `VaultError` (Task 1); `elaris_ui::credentials::{Credentials, CredentialError}`.
- Produces:
  - `crypto::seal(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8>` and `crypto::open(key: &[u8; 32], file: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError>`. Envelope: `b"ELPW"`, version byte `1`, 24-byte random nonce, ciphertext with tag. Associated data: the 5-byte header.
  - `pub(crate) enum PasswordStatus { Closed, Opening, Ready, Unavailable(String) }` (Clone, PartialEq).
  - `pub(crate) struct PasswordService` with:
    - `fn new(file: PathBuf, profile: ProfileId, credentials: Credentials) -> Arc<Self>` (spawns the thread lazily on first `open`)
    - `fn open(&self)` — idempotent; on the service thread: read key from the store; if the file exists, decrypt; if neither exists, wait (key is created on first write).
    - `fn status(&self) -> PasswordStatus`, `fn revision(&self) -> u64`
    - `fn read<R>(&self, f: impl FnOnce(&Vault) -> R) -> Option<R>` (None unless `Ready`)
    - `fn change(&self, f: impl FnOnce(&mut Vault) + Send + 'static)` — applies in memory, bumps revision, queues an encrypted write, calls `crate::engine::wake_all_windows()`.
    - `fn flush(&self)` (blocks until queued writes are done; used by tests and shutdown).
  - Credential store item: service `org.elarisbrowser.Elaris.passwords.{profile.raw()}`, account `vault-key`, secret = 32 random bytes.

Rules the tests pin:
- File exists, key missing or wrong → `Unavailable("…")`, file untouched, later `change` calls are dropped.
- File corrupt or newer version → same, file untouched.
- Credential store `Unsupported`/`Denied`/`Failed` → `Unavailable(reason)`.
- No file and no key → `Ready` with an empty vault; the first write creates the key, then the file (mode 0600 via `write_private_atomic`).
- Opening never happens at startup: only from `open()`, which Tasks 5–7 call when a login event arrives or the settings page is shown.

- [ ] **Step 1: Write the failing tests** in `service_tests.rs` (each uses `tempfile::tempdir()` and `Credentials::memory()`; wait with `flush()` and a bounded poll of `status()`):
  - `seal_open_round_trip`, `open_with_wrong_key_fails`, `open_tampered_byte_fails`
  - `first_save_creates_key_and_file` — `open`, `change(save ann/p)`, `flush`; file exists, starts with `b"ELPW\x01"`, does not contain `b"ann"` or the password; the store has the key.
  - `reopen_reads_saved_logins` — new service, same dir and store → `Ready`, one login.
  - `wrong_key_keeps_file` — overwrite the stored key with other bytes; new service → `Unavailable`, `change` + `flush` leaves the file bytes identical.
  - `corrupt_file_keeps_file`, `newer_version_keeps_file` (seal `{"version":2,…}` with the real key).
  - `profiles_do_not_share_vaults` — two services, profiles 1 and 2, same store, different dirs: each sees only its own login.
- [ ] **Step 2: Run** `cargo test --locked passwords::` — expect FAIL.
- [ ] **Step 3: Implement** `crypto.rs`, `service.rs`, the `Paths` field and `ProfileShared::passwords`. Use `XChaCha20Poly1305` with `OsRng` for nonce and key.
- [ ] **Step 4: Run** `cargo test --locked passwords::` and `cargo test --locked -p elaris-core` — expect PASS. Run `cargo metadata --locked --no-deps --format-version 1 >/dev/null`.
- [ ] **Step 5: Commit** `feat(passwords): encrypt the vault with a key from the system store`.

---

### Task 3: Ladybird patch and bridge (native)

**Files:**
- Create: `bridge/patches/password-forms.patch` (LibWeb + WebContent + LibWebView C++), `bridge/patches/password-forms-ipc.patch` (`Services/WebContent/WebContentClient.ipc`), `bridge/src/password_forms.h`, `bridge/src/password_forms.cpp`, `bridge/tests/password_forms.cpp`, `bridge/tests/login.html`
- Modify: `bridge/patches/accessibility-text-selection-ipc.patch` (append `fill_login_form` to `WebContentServer.ipc`, at the end of the endpoint), `bridge/CMakeLists.txt`, `bridge/include/elaris_ladybird.h`, `bridge/src/bridge.cpp`, `bridge/README.md`

**Interfaces:**
- Produces (C ABI, `elaris_ladybird.h`):
  - `ELARIS_LADYBIRD_LOGIN_SUBMITTED = 49` — `text` origin, `selection` username, `destination` password. The bridge wipes its copies (`explicit_bzero`/volatile loop) right after the callback returns.
  - `ELARIS_LADYBIRD_LOGIN_FIELD = 50` — `text` origin, `caret[4]` = x, y, width, height in device pixels relative to the view's viewport (same as `ELARIS_LADYBIRD_IME_CARET`), `value` 0 = gone, 1 = username field, 2 = password field.
  - `int32_t elaris_ladybird_fill_login(ElarisLadybirdView*, char const* origin, char const* username, char const* password);` — returns an error for a private view, a non-owner thread or null arguments.
- Ladybird hooks (exact places, per the recon):
  - `PageClient` (`Libraries/LibWeb/Page/Page.h`, next to `page_did_focus_web_authentication_field`): `virtual void page_did_submit_login_form(HTML::CrossProcessId document_id, Utf16String username, Utf16String password) {}`, `virtual void page_did_focus_login_field(HTML::CrossProcessId document_id, CSSPixelRect rect, u8 kind) {}`, `virtual void page_did_blur_login_field() {}`.
  - Submit: `RustDOMHooks::form_step`, `case FireSubmitEvent` in `Libraries/LibWeb/DOM/Node.cpp` (chain via `THEN` on `peek`), before `dispatch_event`: if the form has a password `HTMLInputElement` with a non-empty value, find the username (first field with `autocomplete` containing `username`; else the nearest text/email input before the first password input in tree order) and report.
  - Focus/blur: `HTMLInputElement::did_receive_focus` / `did_lose_focus` (`Libraries/LibWeb/HTML/HTMLInputElement.cpp`): for a password input, or a text/email input whose form has a password input, report focus with the rect computed in a `deferred_invoke` (do not force layout inside focus steps), and blur.
  - `Services/WebContent/PageClient.{h,cpp}`: forward with device-pixel conversion (`enclosing_device_rect`) via new routed `WebContentClient.ipc` messages `did_submit_login_form`, `did_focus_login_field`, `did_blur_login_field`.
  - `Libraries/LibWebView/WebContentPage.{h,cpp}` (cpp via `THEN` on `peek`): **verify** with `hosted_document_with_id(document_id)` that the document is top-level and its origin equals the top-level origin, and that the origin is `http`/`https`; drop the message otherwise. Translate the rect by `local_root_offset`. Then call new `ViewImplementation` members `Function<void(String origin, String username, String password)> on_login_form_submitted` and `Function<void(Optional<String> origin, Gfx::IntRect, u8 kind)> on_login_field_focus` (header via `THEN` on `peek`; add an inline `void fill_login_form(String origin, Utf16String username, Utf16String password)` that calls `focused_navigable_host().async_fill_login_form(...)`).
  - `ConnectionFromClient::fill_login_form(Web::PageId, String origin, Utf16String username, Utf16String password)` (chain on `accessibility-text-selection`): find `hosted_focused_navigable()->active_document()->focused_area()`; refuse unless it is an `HTMLInputElement` in a form whose document origin serialises to `origin` and is top-level; set the username field (if found) and password field with `set_value`, then dispatch `input` (bubbles, composed) and `change` (bubbles) on each, as `did_select_files` does.
- `bridge/src/password_forms.{h,cpp}`: `class Elaris::PasswordForms { PasswordForms(WebView::ViewImplementation&, Publish submitted, Publish focus); ~PasswordForms(); void fill(...); }` installing and clearing the two `on_*` hooks; drops everything when `view.is_private() == WebView::IsPrivate::Yes`. Owned by `ElarisLadybirdView` as a `unique_ptr`, declared next to `passkeys`.
- `bridge/CMakeLists.txt`: add `password-forms` to the `THEN` chains named above or as its own `elaris_patch_ladybird(password-forms <files>)` for files no patch owns (`Page/Page.h`, `HTML/HTMLInputElement.cpp`, `Services/WebContent/PageClient.{h,cpp}`, `LibWebView/WebContentPage.h`); split the patch file if one patch cannot both own and chain. Add `elaris_patch_ladybird_ipc(password-forms-ipc Services/WebContent/WebContentClient.ipc)`. Compile `password_forms.cpp` into the bridge; add the test executable and `add_test(NAME elaris_ladybird_password_forms …)` like `elaris_ladybird_download_smoke`.

- [ ] **Step 1: Write the failing native test** `bridge/tests/password_forms.cpp`, reusing the loopback HTTP server from `bridge/tests/download_smoke.cpp` to serve `login.html` (a form with `#user` text, `#pass` password, submit button posting to `/done`, and an `<iframe>` from a second loopback port carrying the same form). Cases:
  - `submit_reports_login` — type `ann` / `hunter2` with key events, press Enter; expect one `LOGIN_SUBMITTED` with `text` = `http://127.0.0.1:<port>`, username `ann`, password `hunter2`.
  - `focus_reports_rect_and_blur_reports_gone` — click `#pass`; expect `LOGIN_FIELD` value 2 with a rect inside the view; click the page body; expect value 0.
  - `fill_fills_focused_form` — focus `#user`, call `elaris_ladybird_fill_login(origin, "bob", "s3cret")`; then read back via `document.querySelector('#user').value` through the existing JS evaluation path (or submit and observe `LOGIN_SUBMITTED` with `bob`/`s3cret`).
  - `fill_refuses_other_origin` — same, but pass `http://127.0.0.1:1`; expect the fields unchanged.
  - `frame_login_is_not_reported` — submit the iframe's form; expect no `LOGIN_SUBMITTED`.
  - `private_view_reports_nothing` — repeat the submit in `elaris_ladybird_create_private_view`; expect no event, and `elaris_ladybird_fill_login` returns an error.
- [ ] **Step 2: Build and run it to see it fail** — `./elaris build --ladybird` then `ctest --test-dir build/cpp-ladybird --output-on-failure -R elaris_ladybird_password_forms`; expect build failure (symbols missing).
- [ ] **Step 3: Implement** the patches, the hook class, the C ABI and the CMake wiring above. Check the patches apply with `./elaris patches check`.
- [ ] **Step 4: Run** the native test (PASS), the existing `ctest --test-dir build/cpp-ladybird -R 'elaris_ladybird_(smoke|engine_features|passkey)'` (PASS), and `./elaris check --only` for C++ formatting if listed by `./elaris check --list`.
- [ ] **Step 5: Document** both patches in `bridge/README.md` (one paragraph each: what they add, why upstream lacks it, when to drop them).
- [ ] **Step 6: Commit** `feat(bridge): report login forms and fill a chosen login`.

---

### Task 4: Rust plumbing from bridge to app

**Files:**
- Create: `src/engine_api/passwords.rs`, `src/ladybird/passwords.rs`
- Modify: `src/engine_api.rs` (re-export), `src/ladybird.rs` (`Event::LoginSubmitted(SubmittedLogin)`, `Event::LoginField(Option<LoginField>)`), `src/ladybird/bridge/callback.rs` (`RawEvent` unchanged; decode kinds 49 and 50), `src/ladybird/bridge/ffi.rs` (declare `elaris_ladybird_fill_login`), `src/ladybird/bridge/view.rs` (`pub fn fill_login(&mut self, origin: &str, username: &str, password: &Secret) -> Result<(), String>`; wipe its `CString`s after the call), `src/engine/updates.rs` (`Update::LoginSubmitted(TabId, SubmittedLogin)`, `Update::LoginField(TabId, Option<LoginField>)`, both routed in `update_tab`), `src/engine/runtime.rs` (map events; drop both when `view.view.is_private()`), `src/engine/commands.rs` (`ViewCommand::FillLogin { origin: String, username: String, password: Secret }`), `src/engine/ownership_tests.rs` (add `FillLogin` to `prompt_replies_stay_with_the_profile_that_owns_the_view`), `src/browser/state.rs` (`Polled.logins_submitted: Vec<(TabId, SubmittedLogin)>`, `Polled.login_fields: Vec<(TabId, Option<LoginField>)>`), `src/browser/engine_sync.rs` (fill them)

**Interfaces:**
- Consumes: `Secret` (Task 1); C ABI (Task 3).
- Produces:
  - `pub struct SubmittedLogin { pub origin: String, pub username: String, pub password: Secret }` (manual redacted `Debug`, `Clone`, `PartialEq`).
  - `pub enum LoginFieldKind { Username, Password }`; `pub struct LoginField { pub origin: String, pub kind: LoginFieldKind, pub rect: [i32; 4] }`.
  - `SubmittedLogin::from_parts(origin: &str, username: &str, password: &[u8]) -> Option<Self>` and `LoginField::from_parts(origin: &str, value: i32, rect: [i32; 4]) -> Option<Option<Self>>` in `src/ladybird/passwords.rs`. Both normalise the origin through `PermissionStore::origin` and reject non-http(s), empty passwords, invalid UTF-8 and unknown `value`s.
  - `Polled.logins_submitted`, `Polled.login_fields` (consumed by Tasks 5 and 6).

- [ ] **Step 1: Write the failing tests:** in `src/ladybird/passwords.rs` `#[cfg(test)]`: `parts_normalise_origin` (`HTTPS://A.Example:443` → `https://a.example`), `parts_reject_file_and_opaque` (`file:///x`, `null`), `parts_reject_empty_password`, `field_value_zero_is_gone`, `field_unknown_kind_is_rejected`; in `src/engine/commands.rs` tests `fill_command_debug_is_redacted`; in `src/browser/tests/` `login_updates_reach_polled` (use `Engine::fake()`, send both updates, `browser.poll()` returns them for that tab); add `FillLogin` to the ownership test.
- [ ] **Step 2: Run** `cargo test --locked passwords` and `cargo test --locked ownership` — expect FAIL.
- [ ] **Step 3: Implement** the types, decoding and routing.
- [ ] **Step 4: Run** the same tests (PASS), then `cargo build --locked --features ladybird-bridge` and plain `cargo build --locked` (both succeed).
- [ ] **Step 5: Commit** `feat(engine): carry login form events and the fill command`.

---

### Task 5: Save and update popover with the key button

**Files:**
- Create: `src/app/passwords.rs`, `src/ui/passwords/mod.rs`, `src/ui/passwords/offer.rs`, `src/app/tests/passwords.rs`, `src/app/tests/password_shots.rs`
- Modify: `src/app/state.rs` (`password_offer: Option<PasswordOffer>`), `src/app/construction.rs` (init `None`), `src/app/lifecycle/poll.rs` (call `crate::app::passwords::poll(state, &mut polled)` after the form picker), `src/ui/omnibox/address_bar.rs` and `src/ui/sidebar/mod.rs` (add `passwords::key_button(state, theme, overlays)` beside the bookmark star in both address fields), `src/ui/mod.rs`, `src/ui/gallery.rs`

**Interfaces:**
- Consumes: `PasswordService` (`open`, `read`, `change`, `status`), `Vault::decide/save/never`, `Polled.logins_submitted`.
- Produces:
  - `pub(crate) struct PasswordOffer { pub tab: TabId, pub origin: String, pub username: TextEdit, pub password: Secret, pub update: Option<u64>, pub open: bool }`.
  - `AppState::passwords(&self) -> Option<Arc<PasswordService>>` (None in private windows or without storage).
  - `AppState::accept_password_offer(&mut self)`, `AppState::never_for_offer(&mut self)`, `AppState::dismiss_password_offer(&mut self)`, `AppState::toggle_password_popover(&mut self)`.
  - `pub(crate) fn key_button(state: &AppState, theme: &Theme, overlays: &mut Overlays) -> Option<El>` — `None` in private windows; shown when the active tab's origin has saved logins or an offer exists for the active tab; element key `password-key`; icon `icons::PASSKEY`; help `Passwords for this site`. With an open offer it hosts a `Popover` (bookmark-editor pattern) placed `Side::Bottom, Align::End`, otherwise a menu listing the site's logins (Task 6 reuses it).

Behaviour the tests pin: a submit calls `service.open()`; if not yet `Ready`, the submission waits in `PasswordOffer` (`update` decided once `Ready`); `SaveOffer::Nothing` drops it. The popover opens on the submitting tab; it stays through navigations of that tab; closing the tab, a new submit, `Save`, `Never for this site` or `Not now` drops it. The username field is editable; the password is shown masked and never as text.

- [ ] **Step 1: Write the failing tests** in `src/app/tests/passwords.rs` (Runtime + `Engine::fake()` as in `src/app/tests/page_menu.rs`; seed `PasswordService` with `Credentials::memory()` and a temp dir):
  - `submit_offers_save` — send `Update::LoginSubmitted`; after `poll`, `password_offer` is `Some` with `update == None`; the UI tree has `password-key` and the title `Save password for a.example?`.
  - `save_writes_vault` — `accept_password_offer`; `flush`; vault has the login; offer gone.
  - `changed_password_offers_update` — title `Update password for a.example?`.
  - `identical_submit_offers_nothing`.
  - `never_hides_future_offers`.
  - `offer_survives_navigation` — navigate the tab (`TabUpdate` URL change) after the submit; offer still open.
  - `offer_drops_with_tab` — close the tab; offer gone.
  - `private_window_never_offers` — `make_private()`, send the update; no offer, no `password-key`, vault untouched.
- [ ] **Step 2: Run** `cargo test --locked app::tests::passwords` — expect FAIL.
- [ ] **Step 3: Implement** the state, methods, `poll` and the UI (Popover with title, editable username `TextInput`, masked password row, `Save`/`Update` `ButtonVariant::Submit`, `Never for this site` and `Not now` `ButtonVariant::Neutral`).
- [ ] **Step 4: Run** the tests (PASS). Add gallery rows (save, update) and a `password_shots` test modelled on `src/app/tests/passkey_shots.rs`; render with `ELARIS_PASSWORD_SHOTS=<scratch dir> cargo test --locked password_screenshots -- --ignored` and look at the images in light and dark.
- [ ] **Step 5: Commit** `feat(passwords): offer to save and update logins`.

---

### Task 6: Fill menu

**Files:**
- Create: `src/ui/passwords/fill_menu.rs`
- Modify: `src/app/passwords.rs`, `src/app/state.rs` (`login_menu: Option<LoginMenu>`), `src/app/construction.rs`, `src/ui/window.rs` (render the menu with the other page overlays), `src/ui/components/menu/mod.rs` (Escape closes it, next to `form_picker::cancel`), `src/app/tests/passwords.rs`

**Interfaces:**
- Consumes: `Polled.login_fields`; `ViewCommand::FillLogin`; `key_button` (Task 5).
- Produces:
  - `pub(crate) enum LoginAnchor { Field([f32; 4]), KeyButton }`; `pub(crate) struct LoginMenu { pub tab: TabId, pub origin: String, pub anchor: LoginAnchor }`.
  - `AppState::fill_login(&mut self, id: u64)` — reads the login (origin must equal `menu.origin` and the tab's current origin), sends `ViewCommand::FillLogin`, closes the menu, returns focus to the page with `tx.focus(viewport::focus_key(&state.browser), false)`.
  - `pub(crate) fn cancel(state: &mut AppState) -> bool`.

Rules: `LoginField(Some)` for the input page tab whose origin has logins opens the menu anchored under the field rect (convert device px to logical with the window scale factor, then to window coordinates with `super::peek::page_point` / `viewport::page_origin`, as `form_picker` does); `LoginField(None)` closes a `Field`-anchored menu. The key button opens the same list anchored to `password-key`. Rows: username (lead icon `PERSON`), hint `••••••••`; footer `Manage passwords` opens `elaris://settings/passwords`. The form picker and an open save popover take precedence (no menu while either is open).

- [ ] **Step 1: Write the failing tests:**
  - `field_focus_opens_fill_menu` — saved login on `https://a.example`; `Update::LoginField(tab, Some(Password at [10,20,200,30]))`; after poll `login_menu` is `Some`, anchored under the rect.
  - `choosing_login_sends_fill` — `fill_login(id)`; `sent(&fake)` contains `ViewCommand::FillLogin { origin: "https://a.example", username: "ann", .. }` and the password equals the saved one.
  - `fill_menu_skips_other_origin` — field on `https://b.example`; no menu.
  - `blur_closes_fill_menu`, `escape_closes_fill_menu`.
  - `private_window_never_fills`.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS; add a gallery row and a shot.
- [ ] **Step 5: Commit** `feat(passwords): fill a chosen login from a menu under the field`.

---

### Task 7: Settings → Passwords

**Files:**
- Create: `src/ui/internal/settings/passwords.rs`
- Modify: `src/ui/internal/settings/mod.rs` (new `Category`, `NavItem { key: "settings-passwords", title: "Passwords", group: Some(<same group as privacy>), icon: &icons::PASSKEY }`, placed right after Privacy), `crates/elaris-session/src/internal.rs` (add `"passwords"` to the settings sections), `src/app/state.rs` (`password_filter: TextEdit`, `password_edit: Option<PasswordEdit>`, `revealed_password: Option<u64>`), `src/app/construction.rs`, `src/app/passwords.rs`, `src/app/tests/settings_shots.rs` (fixture `settings-passwords` seeding three logins and one never site)

**Interfaces:**
- Consumes: `PasswordService` (Task 2), `Vault` edit API (Task 1), `Tx::copy_secret` (`crates/elaris-ui/src/clipboard/tx.rs`).
- Produces:
  - `ENTRIES = [&SAVED, &NEVER]` with keywords `["password", "login", "credentials", "autofill"]`.
  - `pub(crate) struct PasswordEdit { pub id: u64, pub username: TextEdit, pub password: TextEdit /* .secure() */ }`.
  - `AppState::reveal_password(&mut self, id: u64)` (toggles; on macOS goes through Task 8's gate), `AppState::copy_password(&mut self, id: u64, tx: &mut Tx)` (`copy_secret` with a 30-second clear), `AppState::start_password_edit(&mut self, id: u64)`, `AppState::save_password_edit(&mut self)`, `AppState::delete_password(&mut self, id: u64)`, `AppState::forget_never(&mut self, origin: &str)`.

Page layout (model: `sites.rs`): section `Saved passwords` with a filter row (`row::filter` over `password_filter`, matching origin or username), one row per login keyed `password-{id}`: title = host, detail = username, then masked or revealed password, icon buttons reveal (`LOCK`/eye if one exists), copy (`COPY`), edit, delete (`CLOSE`). Section `Never saved` lists origins with a remove button. Showing the page calls `service.open()`. States: `Opening` → muted "Opening…"; `Unavailable(reason)` → the unavailable copy; private window → the private copy; empty → the empty copy. Revealed password hides again when the page is left.

- [ ] **Step 1: Write the failing tests** in `src/app/tests/passwords.rs` and the existing settings tests:
  - `settings_lists_saved_logins` (three rows `password-1..3`), `settings_filter_matches_username_and_host`, `delete_removes_login`, `edit_changes_username_and_password`, `forget_never_removes_site`, `copy_uses_secret_clipboard` (the clipboard op recorded by the test `Tx` is a secret copy), `unavailable_store_shows_reason`, `private_window_shows_private_copy`.
  - The existing `every_category_has_a_route_section_and_back` and `every_visible_entry_has_its_row_and_every_row_its_entry` must pass with the new category.
- [ ] **Step 2: Run** `cargo test --locked settings` and `cargo test --locked app::tests::passwords` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS. Render `ELARIS_SETTINGS_SHOTS=<scratch dir> cargo test --locked settings_screenshots -- --ignored` and inspect the Passwords page in light and dark.
- [ ] **Step 5: Commit** `feat(settings): add a Passwords page`.

---

### Task 8: macOS reveal/copy gate

**Files:**
- Create: `src/platform/macos/local_auth.rs`, `src/platform/local_auth.rs` (cross-platform facade)
- Modify: `src/platform/macos/mod.rs`, `src/platform/mod.rs`, `Cargo.toml` (macOS target dependency `objc2-local-authentication = { version = "0.3", default-features = false, features = ["std", "LAContext", "block2"] }`), `src/app/passwords.rs`

**Interfaces:**
- Produces: `pub(crate) fn authenticate(reason: &str, done: impl FnOnce(bool) + Send + 'static)` — macOS: `LAContext` `evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)`; others: calls `done(true)` immediately. Reason text: `reveal a saved password` / `copy a saved password`. `reveal_password` and `copy_password` run their effect only after `done(true)`, landing back on the UI thread through the app's existing task/`Latest` mechanism.

- [ ] **Step 1: Write the failing test** `reveal_waits_for_authentication` using a test seam `#[cfg(test)] fn set_authenticator(fn(&str) -> bool)`: with a denying authenticator, `reveal_password` leaves `revealed_password` `None` and `copy_password` records no clipboard op.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS on Linux; `cargo check --locked --target aarch64-apple-darwin` if the target is installed, otherwise record macOS as unbuilt.
- [ ] **Step 5: Commit** `feat(platform): ask for the device owner before showing a password on macOS`.

---

### Task 9: Clear browsing data option

**Files:**
- Modify: `crates/elaris-core/src/settings.rs` (`BrowsingDataKind::Passwords`, key `passwords`, label `Passwords`; **not** in the default selection and not in clear-on-quit), `src/app/clear_data.rs`, `src/ui/internal/clear_data.rs`, `src/ui/internal/settings/privacy.rs` (exclude `Passwords` from clear-on-quit switches), `src/app/passwords.rs` (`service.change(|v| v.clear())` when confirmed)

- [ ] **Step 1: Write the failing tests:** `clear_data_keeps_passwords_by_default` (confirm with defaults → vault unchanged), `clear_data_passwords_kind_clears_vault`, `passwords_kind_round_trips_key` in elaris-core.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: Run** — PASS; `cargo test --locked -p elaris-core`.
- [ ] **Step 5: Commit** `feat(privacy): let clearing browsing data include saved passwords`.

---

### Task 10: Docs and end-to-end check

**Files:**
- Create: `docs/passwords.md` (how it works with the layer table style of `docs/passkeys.md`, the rules, the vault format, the credential store item name, known limits: fetch-only logins, frames, HTTP auth, no import/generation; platform verification status)
- Modify: `docs/README.md` (link it)

- [ ] **Step 1:** `./elaris check` — expect a clean run; fix anything it reports.
- [ ] **Step 2:** Plain `cargo build --locked` (UI-only) — succeeds.
- [ ] **Step 3:** Manual on Linux with `./elaris run` (full engine): serve `bridge/tests/login.html` on `python3 -m http.server` in a scratch dir; log in → save popover → Save; reload, focus the password field → menu → choose → fields filled; change the password → Update; Never; Settings → Passwords shows, reveals, copies, edits, deletes; a private window shows no key, no popover, no menu. Repeat save and fill on one real site. Confirm `passwords.bin` has no plaintext (`strings` shows no username or password) and the key is in the keyring (`secret-tool search service org.elarisbrowser.Elaris.passwords.1` or Seahorse).
- [ ] **Step 4:** Record the result, the checks run and that macOS was not exercised in `docs/passwords.md`.
- [ ] **Step 5: Commit** `docs(passwords): describe the password manager and its limits`.
