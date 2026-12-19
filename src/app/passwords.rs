// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins for a window: its profile's password service, never in a private window, the
//! offers to save or update a login a tab submitted, and the menu of saved logins to fill.

mod auth;

use std::sync::Arc;
use std::time::{Duration, Instant};

use elaris::engine_api::{LoginField, SubmittedLogin};
use elaris::passwords::{SaveOffer, SealedSecret, Secret, Vault};
use elaris_core::permissions::PermissionStore;
use elaris_ui::{TextEdit, Tx};

use super::AppState;
use crate::browser::Polled;
use crate::engine::ViewCommand;
use crate::password_service::{PasswordService, PasswordStatus, Reply};
use crate::tab::{Tab, TabId};
use crate::toast::Toast;
use crate::ui::icons;
use elaris_session::internal::{InternalPage, InternalRoute};

#[cfg(test)]
pub(crate) use auth::CANT_CHECK;
use auth::PasswordAction;
pub(super) use auth::poll_auth;
pub(crate) use auth::{AuthPrompt, PasswordAuth};

/// The Settings category that lists saved logins.
const PASSWORD_SETTINGS: &str = "settings-passwords";
/// How long an offer to save a login waits for an answer before it goes, password and all.
const OFFER_LIFETIME: Duration = Duration::from_secs(5 * 60);
/// How long the menu under a field takes no choice after it opens, so a press meant for the page,
/// or one a page lured there, doesn't fill a login.
pub(crate) const FILL_MENU_ARMS_AFTER: Duration = Duration::from_millis(500);
/// How long the popover offering to save a login takes no answer after it appears, so a click
/// meant for the page, or one a page lured there, doesn't save, update or refuse a login.
const OFFER_ARMS_AFTER: Duration = Duration::from_millis(500);
/// How long a revealed password shows.
const REVEAL_HIDES_AFTER: Duration = Duration::from_secs(30);
/// How long a copied password stays on the clipboard.
const COPY_CLEARS_AFTER: Duration = Duration::from_secs(30);

/// A login a tab submitted that the person may save. It stays through the tab's navigations, since
/// a submit usually navigates, and goes with the tab, a new submit in it, the person's answer, a
/// few minutes, or, once its popover is closed, the tab leaving its site.
pub(crate) struct PasswordOffer {
    pub(crate) tab: TabId,
    /// The submitting document's origin, which the login is saved for.
    pub(crate) origin: String,
    /// What the form sent, which the person may correct before saving.
    pub(crate) username: TextEdit,
    password: SealedSecret,
    /// The old password a change-password form also sent.
    current: Option<SealedSecret>,
    /// The saved login whose password changed, when the offer is to update it.
    pub(crate) update: Option<u64>,
    /// The username `update` was decided for; editing it decides again.
    decided_for: String,
    /// Whether the popover shows; closing it keeps the offer behind the key button.
    pub(crate) open: bool,
    /// False until the vault has opened and decided what to offer; nothing shows until then.
    pub(crate) decided: bool,
    submitted: Instant,
    /// When the popover last appeared; its answers take no press for [`OFFER_ARMS_AFTER`].
    shown: Instant,
}

/// Where the login menu hangs: under the focused field, as `[x, y, width, height]` in logical
/// pixels relative to the page, or from the key button in the address field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LoginAnchor {
    Field([f32; 4]),
    KeyButton,
}

/// The saved logins for a tab's site, offered to fill. It lists usernames only; a password is
/// read from the vault when the person chooses its login.
pub(crate) struct LoginMenu {
    pub tab: TabId,
    pub origin: String,
    pub anchor: LoginAnchor,
    /// The tab's address when the menu opened. The engine reports no blur when a page with a
    /// focused field goes, so a menu under a field closes once the address changes.
    url: String,
    /// Whether the page has held the focus since the menu opened. A menu under a field has no
    /// scrim, so it closes once the focus leaves the page for anything but the menu.
    page_focused: bool,
    opened: Instant,
}

/// Whether the active tab's site has saved logins, which shows the key button, and a focused field
/// waiting for the vault to open. Polls refresh it when the tab, its page or the vault changes, so
/// a frame never reads the vault for it.
#[derive(Default)]
pub(crate) struct SiteLogins {
    tab: Option<TabId>,
    /// The committed address the answer is for.
    page: String,
    revision: u64,
    any: bool,
    /// A login field that took the focus before the vault was open.
    waiting: Option<(TabId, LoginField)>,
}

/// A saved login Settings is editing. The password field starts empty: saving it empty keeps
/// the saved password, so the old one never enters a field.
pub(crate) struct PasswordEdit {
    pub id: u64,
    pub username: TextEdit,
    pub password: TextEdit,
}

/// What Settings → Passwords shows.
pub(crate) enum PasswordPage {
    /// A private window shows no saved logins.
    Private,
    /// The vault is loading, or hasn't been asked to yet.
    Opening,
    /// The vault can't open now, for the reason given; it may on another try.
    Unavailable(String),
    /// The saved passwords can't be read, for the reason given; removing them starts afresh.
    Unreadable(String),
    /// Another Elaris has them open.
    InUse,
    Ready {
        /// By site, then username.
        logins: Vec<SavedLogin>,
        /// The origins never offered a save.
        never: Vec<String>,
    },
}

/// A saved login as Settings lists it. Only the revealed one carries its password.
pub(crate) struct SavedLogin {
    pub id: u64,
    pub origin: String,
    pub username: String,
    pub revealed: Option<Secret>,
}

/// What a write the service hasn't answered yet did, to say so if it fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteKind {
    Save,
    Change,
    Delete,
    Restore,
    Clear,
}

impl WriteKind {
    fn failure(self) -> &'static str {
        match self {
            Self::Save => "Could not save the password",
            Self::Change => "Could not change saved passwords",
            Self::Delete => "Could not delete the password",
            Self::Restore => "Could not restore the password",
            Self::Clear => "Could not remove saved passwords",
        }
    }
}

/// A write waiting for the service's answer.
pub(crate) struct PendingWrite {
    kind: WriteKind,
    reply: Reply,
    /// What a toast says once it succeeded, if anything.
    done: Option<&'static str>,
}

/// How a login's site reads: its host for `https` on the default port, otherwise the whole
/// origin, so a plain `http` or other-port login is told apart from it.
pub(crate) fn site_label(origin: &str) -> &str {
    origin.strip_prefix("https://").unwrap_or(origin)
}

impl AppState {
    /// What Settings → Passwords shows now. Reads the vault; it opens when the page shows.
    pub(crate) fn password_page(&self) -> PasswordPage {
        if self.browser.private {
            return PasswordPage::Private;
        }
        let Some(service) = self.passwords() else {
            return PasswordPage::Unavailable("this profile has no storage".to_owned());
        };
        match service.status() {
            PasswordStatus::Closed | PasswordStatus::Opening => return PasswordPage::Opening,
            PasswordStatus::Unavailable(reason) => return PasswordPage::Unavailable(reason),
            PasswordStatus::Unreadable(reason) => return PasswordPage::Unreadable(reason),
            PasswordStatus::InUse => return PasswordPage::InUse,
            PasswordStatus::Ready => {}
        }
        let revealed = self.revealed_password.map(|(id, _)| id);
        service
            .read(|vault| {
                let mut logins: Vec<_> = vault
                    .logins()
                    .iter()
                    .map(|login| SavedLogin {
                        id: login.id,
                        origin: login.origin.clone(),
                        username: login.username.clone(),
                        revealed: (revealed == Some(login.id)).then(|| login.password.unseal()),
                    })
                    .collect();
                logins.sort_by_cached_key(|login| {
                    let host = PermissionStore::host(&login.origin);
                    (host, login.origin.clone(), login.username.clone(), login.id)
                });
                PasswordPage::Ready {
                    logins,
                    never: vault.never_list().map(str::to_owned).collect(),
                }
            })
            .unwrap_or(PasswordPage::Opening)
    }

    /// Tries to open the saved passwords again after they couldn't be.
    pub(crate) fn retry_passwords(&mut self) {
        if let Some(service) = self.passwords() {
            service.retry();
        }
    }

    /// Removes the saved passwords Settings couldn't read, so saving can start afresh, once the
    /// device owner says so.
    pub(crate) fn remove_unreadable_passwords(&mut self, tx: &mut Tx) {
        self.clear_passwords(tx);
    }

    /// Turns offering to save and fill passwords on or off. Saved logins stay either way.
    pub(crate) fn set_password_manager(&mut self, enabled: bool) {
        if self.settings.password_manager == enabled {
            return;
        }
        self.settings.set_password_manager(enabled);
        self.save_setting(elaris_core::settings::SettingsChange::PasswordManager(
            enabled,
        ));
        if !enabled {
            self.password_offers.clear();
            self.login_menu = None;
        }
    }

    /// Shows the saved login's password in its row once the device owner authenticates, or hides
    /// it again. One shows at a time, for half a minute.
    pub(crate) fn reveal_password(&mut self, id: u64, tx: &mut Tx) {
        if self.revealed_password.is_some_and(|(shown, _)| shown == id) {
            self.revealed_password = None;
            return;
        }
        self.revealed_password = None;
        if self.has_login(id) {
            self.with_owner(PasswordAction::Reveal(id), tx);
        }
    }

    /// Copies the saved login's password once the device owner authenticates. See
    /// [`copy_password_now`](Self::copy_password_now).
    pub(crate) fn copy_password(&mut self, id: u64, tx: &mut Tx) {
        if self.has_login(id) {
            self.with_owner(PasswordAction::Copy(id), tx);
        }
    }

    /// Opens the form that changes the saved login's username or password, once the device owner
    /// authenticates.
    pub(crate) fn start_password_edit(&mut self, id: u64, tx: &mut Tx) {
        if self.has_login(id) {
            self.with_owner(PasswordAction::Edit(id), tx);
        }
    }

    /// Removes the saved login once the device owner authenticates, with a toast whose Undo puts
    /// it back.
    pub(crate) fn delete_password(&mut self, id: u64, tx: &mut Tx) {
        if self.has_login(id) {
            self.with_owner(PasswordAction::Delete(id), tx);
        }
    }

    /// Whether the vault is open and holds the saved login.
    fn has_login(&self, id: u64) -> bool {
        self.passwords()
            .and_then(|service| service.read(|vault| vault.logins().iter().any(|l| l.id == id)))
            .unwrap_or(false)
    }

    /// Shows the login's password for a while.
    fn reveal_password_now(&mut self, id: u64, tx: &mut Tx) {
        self.revealed_password = Some((id, Instant::now()));
        tx.wake_after(REVEAL_HIDES_AFTER);
    }

    /// Copies the saved login's password where clipboard histories skip it, and clears it from
    /// the clipboard after a while unless something else was copied since.
    fn copy_password_now(&mut self, id: u64, tx: &mut Tx) {
        let password = self.passwords().and_then(|service| {
            service
                .read(|vault| {
                    vault
                        .logins()
                        .iter()
                        .find(|login| login.id == id)
                        .map(|login| login.password.unseal())
                })
                .flatten()
        });
        let Some(password) = password else {
            return;
        };
        tx.copy_secret(password.expose(), COPY_CLEARS_AFTER);
        self.toasts
            .show(tx, Toast::new("Copied password").icon(&icons::COPY));
    }

    /// Opens the edit form without asking the device owner, for screenshots.
    #[cfg(test)]
    pub(crate) fn edit_password_for_test(&mut self, id: u64) {
        self.open_password_edit(id);
    }

    fn open_password_edit(&mut self, id: u64) {
        let username = self.passwords().and_then(|service| {
            service
                .read(|vault| {
                    vault
                        .logins()
                        .iter()
                        .find(|login| login.id == id)
                        .map(|login| login.username.clone())
                })
                .flatten()
        });
        self.password_edit = username.map(|username| PasswordEdit {
            id,
            username: TextEdit::new(username),
            password: TextEdit::default().secure(),
        });
    }

    /// The edit form's username, which its text field edits. See [`discarded_edit`].
    pub(crate) fn password_edit_username(&mut self) -> &mut TextEdit {
        match self.password_edit.as_mut() {
            Some(edit) => &mut edit.username,
            None => discarded_edit(&mut self.password_discarded_edit),
        }
    }

    /// The edit form's new password, which its secure text field edits. See
    /// [`discarded_edit`].
    pub(crate) fn password_edit_password(&mut self) -> &mut TextEdit {
        match self.password_edit.as_mut() {
            Some(edit) => &mut edit.password,
            None => discarded_edit(&mut self.password_discarded_edit),
        }
    }

    /// Closes the edit form without saving.
    pub(crate) fn cancel_password_edit(&mut self) {
        self.password_edit = None;
    }

    /// Whether the edited username already names another saved login for the same site, which
    /// saving refuses.
    pub(crate) fn password_edit_taken(&self) -> bool {
        let Some(edit) = &self.password_edit else {
            return false;
        };
        self.passwords()
            .and_then(|service| {
                service.read(|vault| username_taken(vault, edit.id, &edit.username.text))
            })
            .unwrap_or(false)
    }

    /// Saves the edited username, and the password unless its field was left empty, then closes
    /// the form. A username another login for the site has keeps the form open and changes
    /// nothing.
    pub(crate) fn save_password_edit(&mut self) {
        let Some(service) = self.passwords() else {
            return;
        };
        if self.password_edit.is_none() || self.password_edit_taken() {
            return;
        }
        let Some(edit) = self.password_edit.take() else {
            return;
        };
        let id = edit.id;
        let username = edit.username.text.clone();
        let password =
            (!edit.password.text.is_empty()).then(|| Secret::new(edit.password.text.clone()));
        drop(edit);
        let reply = service.change(move |vault| {
            // Checked again here: another window may have saved the username since.
            if !username_taken(vault, id, &username) {
                vault.edit(id, &username, password.as_ref(), now_ms());
            }
        });
        self.track_write(WriteKind::Change, reply);
    }

    /// Removes the saved login, with a toast whose Undo puts it back. Only the toast keeps the
    /// removed login, sealed, so its password goes once the toast does. A clear since then leaves
    /// nothing to undo.
    fn delete_password_now(&mut self, id: u64, tx: &mut Tx) {
        if self.revealed_password.is_some_and(|(shown, _)| shown == id) {
            self.revealed_password = None;
        }
        if self
            .password_edit
            .as_ref()
            .is_some_and(|edit| edit.id == id)
        {
            self.password_edit = None;
        }
        let Some(service) = self.passwords() else {
            return;
        };
        let removed = service
            .read(|vault| vault.logins().iter().find(|login| login.id == id).cloned())
            .flatten();
        let Some(removed) = removed else {
            return;
        };
        // The generation the login was deleted in, set once the service deleted it.
        let deleted_in = Arc::new(std::sync::OnceLock::new());
        let deleted = Arc::clone(&deleted_in);
        let reply = service.change(move |vault| {
            if vault.delete(id) {
                let _ = deleted.set(vault.generation());
            }
        });
        self.track_write(WriteKind::Delete, reply);
        let site = site_label(&removed.origin).to_owned();
        let detail = if removed.username.is_empty() {
            site
        } else {
            format!("{} on {site}", removed.username)
        };
        let toast = Toast::new("Deleted password")
            .icon(&icons::PASSKEY)
            .detail(detail)
            .action("Undo", move |state: &mut AppState, _| {
                let Some(service) = state.passwords() else {
                    return;
                };
                let removed = removed.clone();
                let deleted_in = Arc::clone(&deleted_in);
                let reply = service.change(move |vault| {
                    if deleted_in.get() == Some(&vault.generation()) {
                        vault.restore(removed);
                    }
                });
                state.track_write(WriteKind::Restore, reply);
            });
        let toast = self.toasts.show_with_id(tx, toast);
        self.password_undo_toasts.push(toast);
    }

    /// Whether the vault lists sites never offered a save, which Settings shows under them.
    pub(crate) fn has_never_saved_sites(&self) -> bool {
        self.passwords()
            .and_then(|service| service.read(|vault| vault.never_list().next().is_some()))
            .unwrap_or(false)
    }

    /// Takes the site off the never list, so it may offer to save again.
    pub(crate) fn forget_never(&mut self, origin: &str) {
        let origin = origin.to_owned();
        if let Some(service) = self.passwords() {
            let reply = service.change(move |vault| {
                vault.forget_never(&origin);
            });
            self.track_write(WriteKind::Change, reply);
        }
    }

    /// Removes every saved login and never-saved site, as Clear Browsing Data does, whether or not
    /// the vault opens, once the device owner says so. A failure shows once the service answers.
    /// Returns whether the clear waits for the device owner's answer.
    pub(crate) fn clear_passwords(&mut self, tx: &mut Tx) -> bool {
        if self.passwords().is_some() {
            self.with_owner(PasswordAction::Clear, tx);
        }
        self.asking_owner_to_clear()
    }

    /// Removes every saved login and never-saved site without asking, and with `announce` says so
    /// once they are gone. Returns whether it asked the service to.
    pub(super) fn clear_passwords_now(&mut self, announce: bool) -> bool {
        let Some(service) = self.passwords() else {
            return false;
        };
        let reply = service.clear();
        self.password_writes.push(PendingWrite {
            kind: WriteKind::Clear,
            reply,
            done: announce.then_some("Saved passwords removed"),
        });
        true
    }

    /// Keeps `reply` until the service answers, to say so if the write failed.
    fn track_write(&mut self, kind: WriteKind, reply: Reply) {
        self.password_writes.push(PendingWrite {
            kind,
            reply,
            done: None,
        });
    }
}

/// Where an edit goes that a password field queued before a poll dropped its offer or edit form:
/// an empty secure field that nothing shows, so the edit is lost rather than a panic. The edit
/// before it is wiped as this one replaces it, and [`poll`] wipes the last.
fn discarded_edit(field: &mut TextEdit) -> &mut TextEdit {
    *field = TextEdit::default().secure();
    field
}

/// Whether another login than `id` for `id`'s site is saved under `username`.
fn username_taken(vault: &Vault, id: u64, username: &str) -> bool {
    let Some(origin) = vault
        .logins()
        .iter()
        .find(|login| login.id == id)
        .map(|login| &login.origin)
    else {
        return false;
    };
    vault
        .logins()
        .iter()
        .any(|login| login.id != id && login.origin == *origin && login.username == username)
}

impl PasswordOffer {
    fn new(tab: TabId, login: SubmittedLogin) -> Self {
        Self {
            tab,
            origin: login.origin,
            username: TextEdit::new(login.username.clone()),
            password: SealedSecret::new(&login.password),
            current: login.current_password.as_ref().map(SealedSecret::new),
            update: None,
            decided_for: login.username,
            open: true,
            decided: false,
            submitted: Instant::now(),
            shown: Instant::now(),
        }
    }

    /// Whether the popover has shown long enough to take an answer.
    fn armed(&self) -> bool {
        self.shown.elapsed() >= OFFER_ARMS_AFTER
    }

    /// The site as the popover names it: the host for `https` on the default port, otherwise
    /// the whole origin.
    pub(crate) fn site(&self) -> &str {
        site_label(&self.origin)
    }

    /// Whether the site is reached over a connection others can read or change.
    pub(crate) fn insecure(&self) -> bool {
        !self.origin.starts_with("https://")
    }

    /// What the vault offers for this login under the username as it stands.
    fn decide_in(&self, vault: &Vault) -> SaveOffer {
        let current = self.current.as_ref().map(SealedSecret::unseal);
        vault.decide(
            &self.origin,
            &self.username.text,
            &self.password.unseal(),
            current.as_ref(),
        )
    }

    /// Makes the offer as old as `age`, as if submitted and shown that long ago.
    #[cfg(test)]
    pub(crate) fn age_by(&mut self, age: Duration) {
        self.submitted = self.submitted.checked_sub(age).unwrap_or(self.submitted);
        self.shown = self.shown.checked_sub(age).unwrap_or(self.shown);
    }
}

impl AppState {
    /// Fills the chosen login into the menu's tab and closes the menu, once the device owner
    /// authenticates where fills ask. Refuses, and fills nothing, unless the login belongs to the
    /// menu's origin and the tab still shows that origin. A menu under a field takes no choice in
    /// its first moment. Returns whether it sent the login, after which focus belongs back on the
    /// page.
    pub(crate) fn fill_login(&mut self, id: u64, tx: &mut Tx) -> bool {
        let Some(menu) = &self.login_menu else {
            return false;
        };
        let field = matches!(menu.anchor, LoginAnchor::Field(_));
        if field && menu.opened.elapsed() < FILL_MENU_ARMS_AFTER {
            return false;
        }
        let Some(menu) = self.login_menu.take() else {
            return false;
        };
        let action = PasswordAction::Fill {
            tab: menu.tab,
            origin: menu.origin,
            id,
            focused_only: field,
        };
        if crate::platform::local_auth::gates_fill() {
            return self.with_owner(action, tx);
        }
        self.run_password_action(action, tx)
    }

    /// Sends the login `id` of `origin` to `tab`, unless the tab left the origin. See
    /// [`ViewCommand::FillLogin`] for `focused_only`.
    fn fill_now(&mut self, tab: TabId, origin: &str, id: u64, focused_only: bool) -> bool {
        let Some(service) = self.passwords() else {
            return false;
        };
        if self.browser.page(tab).and_then(tab_origin).as_deref() != Some(origin) {
            return false;
        }
        let login = service
            .read(|vault| {
                vault
                    .logins_for(origin)
                    .find(|login| login.id == id)
                    .map(|login| (Secret::new(login.username.clone()), login.password.unseal()))
            })
            .flatten();
        let Some((username, password)) = login else {
            return false;
        };
        self.browser.send(
            tab,
            ViewCommand::FillLogin {
                origin: origin.to_owned(),
                username,
                password,
                focused_only,
            },
        );
        true
    }

    /// Lets a menu under a field take a choice at once, as if it had been up a while.
    #[cfg(test)]
    pub(crate) fn arm_login_menu(&mut self) {
        if let Some(menu) = &mut self.login_menu {
            menu.opened = menu
                .opened
                .checked_sub(FILL_MENU_ARMS_AFTER)
                .unwrap_or(menu.opened);
        }
    }

    /// Whether the key button offers the active tab's saved logins. Never in a private window.
    pub(crate) fn active_site_has_logins(&self) -> bool {
        let site = &self.site_logins;
        !self.browser.private
            && self.settings.password_manager
            && site.any
            && self
                .browser
                .active_tab()
                .is_some_and(|tab| site.tab == Some(tab.id()) && site.page == tab.committed_url)
    }

    /// The menu of the active tab's saved logins under the key button, opened or closed again.
    /// The menu under a field gives way to it.
    pub(crate) fn toggle_login_menu(&mut self) {
        if self
            .login_menu
            .as_ref()
            .is_some_and(|menu| menu.anchor == LoginAnchor::KeyButton)
        {
            self.login_menu = None;
            return;
        }
        if !self.active_site_has_logins() || fill_blocked(self) {
            return;
        }
        let Some(tab) = self.browser.active_tab() else {
            return;
        };
        let Some(origin) = tab_origin(tab) else {
            return;
        };
        self.login_menu = Some(LoginMenu {
            tab: tab.id(),
            origin,
            anchor: LoginAnchor::KeyButton,
            url: tab.url.clone(),
            page_focused: false,
            opened: Instant::now(),
        });
    }

    /// The key button's press: the offer's popover when the active tab has an offer, otherwise
    /// the menu of the site's saved logins.
    pub(crate) fn press_password_key(&mut self) {
        if let Some(tab) = self.active_password_offer().map(|offer| offer.tab) {
            self.login_menu = None;
            self.toggle_password_popover(tab);
        } else {
            self.toggle_login_menu();
        }
    }

    /// The usernames saved for the open menu's origin, by id, in the order the menu lists them.
    pub(crate) fn login_menu_rows(&self) -> Vec<(u64, String)> {
        let Some(menu) = &self.login_menu else {
            return Vec::new();
        };
        self.passwords()
            .and_then(|service| {
                service.read(|vault| {
                    vault
                        .logins_for(&menu.origin)
                        .map(|login| (login.id, login.username.clone()))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Whether the open menu's site is reached over a connection others can read or change.
    pub(crate) fn login_menu_insecure(&self) -> bool {
        self.login_menu
            .as_ref()
            .is_some_and(|menu| !menu.origin.starts_with("https://"))
    }

    /// This window's profile password service; `None` in a private window or without storage.
    pub(crate) fn passwords(&self) -> Option<Arc<PasswordService>> {
        if self.browser.private {
            return None;
        }
        #[cfg(test)]
        if let Some(service) = self.shared.made_passwords() {
            return Some(service);
        }
        self.storage.as_ref()?;
        let profile = self._profile.as_ref()?;
        Some(profile.shared().passwords(profile.paths()))
    }

    /// The decided offer for `tab`, which its key button and popover show.
    pub(crate) fn password_offer(&self, tab: TabId) -> Option<&PasswordOffer> {
        if self.browser.private {
            return None;
        }
        self.password_offers
            .iter()
            .find(|offer| offer.tab == tab && offer.decided)
    }

    /// The decided offer for the active tab, which the key button and its popover show.
    pub(crate) fn active_password_offer(&self) -> Option<&PasswordOffer> {
        self.password_offer(self.browser.active_tab()?.id())
    }

    /// The decided offer for the page in Peek, which Peek's own key button shows.
    pub(crate) fn peek_password_offer(&self) -> Option<&PasswordOffer> {
        self.password_offer(self.browser.peek.as_ref()?.page.id())
    }

    fn offer_mut(&mut self, tab: TabId) -> Option<&mut PasswordOffer> {
        self.password_offers
            .iter_mut()
            .find(|offer| offer.tab == tab && offer.decided)
    }

    fn take_offer(&mut self, tab: TabId) -> Option<PasswordOffer> {
        let index = self
            .password_offers
            .iter()
            .position(|offer| offer.tab == tab && offer.decided)?;
        Some(self.password_offers.remove(index))
    }

    /// Saves `tab`'s offered login under the username as the person left it, then drops the
    /// offer. Replacing a saved login's password asks the device owner first, as changing it in
    /// Settings does; saving a new login doesn't. Takes no press while the popover is just
    /// appearing.
    pub(crate) fn accept_password_offer(&mut self, tab: TabId, tx: &mut Tx) {
        let Some(offer) = self.password_offer(tab).filter(|offer| offer.armed()) else {
            return;
        };
        let replaces = self
            .passwords()
            .and_then(|service| service.read(|vault| offer.decide_in(vault)))
            .is_none_or(|choice| matches!(choice, SaveOffer::Update { .. }));
        if replaces {
            self.with_owner(PasswordAction::Update { tab }, tx);
        } else {
            self.save_offer_now(tab, false);
        }
    }

    /// Saves `tab`'s offered login and drops the offer. Decided again against the vault as it is
    /// then: the login whose password changed gets the new one and keeps its username, unless
    /// `may_replace` is false, and an unchanged login is left alone. Returns whether it saved.
    pub(super) fn save_offer_now(&mut self, tab: TabId, may_replace: bool) -> bool {
        let Some(offer) = self.take_offer(tab) else {
            return false;
        };
        let Some(service) = self.passwords() else {
            return false;
        };
        let PasswordOffer {
            origin,
            username,
            password,
            current,
            ..
        } = offer;
        let username = username.text.clone();
        let reply = service.change(move |vault| {
            let password = password.unseal();
            let current = current.as_ref().map(SealedSecret::unseal);
            if !may_replace
                && matches!(
                    vault.decide(&origin, &username, &password, current.as_ref()),
                    SaveOffer::Update { .. }
                )
            {
                return;
            }
            vault.accept(&origin, &username, password, current.as_ref(), now_ms());
        });
        self.track_write(WriteKind::Save, reply);
        true
    }

    /// Adds `tab`'s offered site to the never list, then drops the offer. Takes no press while
    /// the popover is just appearing.
    pub(crate) fn never_for_offer(&mut self, tab: TabId) {
        if !self.password_offer(tab).is_some_and(PasswordOffer::armed) {
            return;
        }
        let Some(offer) = self.take_offer(tab) else {
            return;
        };
        if let Some(service) = self.passwords() {
            let reply = service.change(move |vault| vault.never(&offer.origin));
            self.track_write(WriteKind::Change, reply);
        }
    }

    /// `tab`'s offered username, which the popover's text field edits. See [`discarded_edit`].
    pub(crate) fn offer_username_edit(&mut self, tab: TabId) -> &mut TextEdit {
        match self
            .password_offers
            .iter_mut()
            .find(|offer| offer.tab == tab && offer.decided)
        {
            Some(offer) => &mut offer.username,
            None => discarded_edit(&mut self.password_discarded_edit),
        }
    }

    /// Drops `tab`'s offer without saving anything.
    pub(crate) fn dismiss_password_offer(&mut self, tab: TabId) {
        self.take_offer(tab);
    }

    /// Opens or closes the popover of `tab`'s offer, which stays behind the key button.
    pub(crate) fn toggle_password_popover(&mut self, tab: TabId) {
        if let Some(offer) = self.offer_mut(tab) {
            offer.open = !offer.open;
            if offer.open {
                offer.shown = Instant::now();
            }
        }
    }

    /// Lets the popovers take answers at once, as if they had shown for a moment.
    #[cfg(test)]
    pub(crate) fn arm_password_offers(&mut self) {
        for offer in &mut self.password_offers {
            offer.shown = offer
                .shown
                .checked_sub(OFFER_ARMS_AFTER)
                .unwrap_or(offer.shown);
        }
    }

    /// Closes the popover of `tab`'s offer and keeps the offer behind the key button.
    pub(crate) fn close_password_popover(&mut self, tab: TabId) {
        if let Some(offer) = self.offer_mut(tab) {
            offer.open = false;
        }
    }

    /// Closes the open popover of the page that takes input, as Escape does. Returns whether one
    /// was open.
    pub(crate) fn close_shown_password_popover(&mut self) -> bool {
        let Some(tab) = self.browser.input_page() else {
            return false;
        };
        match self.offer_mut(tab).filter(|offer| offer.open) {
            Some(offer) => {
                offer.open = false;
                true
            }
            None => false,
        }
    }
}

/// Turns this frame's login submits into offers, decides waiting ones once the vault is open, and
/// keeps the fill menu and Settings in step. Returns whether anything the window draws changed.
pub(super) fn poll(state: &mut AppState, polled: &mut Polled, tx: &mut Tx) -> bool {
    if !state.password_discarded_edit.text.is_empty() {
        state.password_discarded_edit = TextEdit::default().secure();
    }
    let submitted = std::mem::take(&mut polled.logins_submitted);
    let submits = !submitted.is_empty();
    let before = offer_shape(state);
    let enabled = state.settings.password_manager;
    match state.passwords().filter(|_| enabled) {
        // A private window, one without storage, or the password manager turned off never offers.
        None => state.password_offers.clear(),
        Some(service) => {
            drop_stale_offers(state);
            for (tab, login) in submitted {
                // A tab, or the page in Peek.
                if state.browser.page(tab).is_none() {
                    continue;
                }
                service.open();
                // A new submit replaces its own tab's offer and no other.
                state.password_offers.retain(|offer| offer.tab != tab);
                state.password_offers.push(PasswordOffer::new(tab, login));
            }
            decide(state, &service);
            if let Some(oldest) = state.password_offers.iter().map(|o| o.submitted).min() {
                tx.wake_after((oldest + OFFER_LIFETIME).saturating_duration_since(Instant::now()));
            }
        }
    }
    let logins_changed = poll_logins(state, polled, tx.focused(), enabled);
    let settings_changed = poll_settings(state);
    let reveal_changed = hide_stale_reveal(state);
    let writes_changed = poll_writes(state, tx);
    submits
        || before != offer_shape(state)
        || logins_changed
        || settings_changed
        || reveal_changed
        || writes_changed
}

/// Drops offers whose tab went, that waited too long, or whose popover was closed and whose tab
/// has since left the offer's site.
fn drop_stale_offers(state: &mut AppState) {
    let browser = &state.browser;
    state.password_offers.retain(|offer| {
        let Some(page) = browser.page(offer.tab) else {
            return false;
        };
        if offer.submitted.elapsed() >= OFFER_LIFETIME {
            return false;
        }
        offer.open || !offer.decided || tab_origin(page).as_deref() == Some(offer.origin.as_str())
    });
}

/// Hides the revealed password once it has shown long enough or the window lost the focus. The
/// focus counts once the window had it with the password shown: the system's prompt may still
/// hold it when the answer comes.
fn hide_stale_reveal(state: &mut AppState) -> bool {
    let focused = state.browser.window_focused();
    let Some((_, shown)) = state.revealed_password else {
        state.reveal_seen_focus = false;
        return false;
    };
    if focused {
        state.reveal_seen_focus = true;
    }
    let stale = shown.elapsed() >= REVEAL_HIDES_AFTER || (!focused && state.reveal_seen_focus);
    if stale {
        state.revealed_password = None;
        state.reveal_seen_focus = false;
    }
    stale
}

/// Says which writes failed once the service answers, and takes away the Undo of deleted logins
/// once a clear succeeded. Returns whether anything changed.
fn poll_writes(state: &mut AppState, tx: &mut Tx) -> bool {
    let mut changed = false;
    let writes = std::mem::take(&mut state.password_writes);
    for write in writes {
        let Some(result) = write.reply.get() else {
            state.password_writes.push(write);
            continue;
        };
        changed = true;
        match result {
            Ok(()) if write.kind == WriteKind::Clear => {
                for toast in std::mem::take(&mut state.password_undo_toasts) {
                    state.toasts.dismiss(toast);
                }
                if let Some(done) = write.done {
                    state
                        .toasts
                        .show(tx, Toast::new(done).icon(&icons::PASSKEY));
                }
            }
            Ok(()) => {}
            Err(reason) => {
                let toast = Toast::new(write.kind.failure())
                    .icon(&icons::PASSKEY)
                    .detail(capitalized(reason));
                state.toasts.show(tx, toast);
                if write.kind == WriteKind::Clear {
                    state.clear_data_status =
                        Some(format!("Could not remove saved passwords: {reason}."));
                }
            }
        }
    }
    let toasts = &state.toasts;
    state
        .password_undo_toasts
        .retain(|id| toasts.shown.iter().any(|shown| shown.id == *id));
    changed
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Opens the vault once Settings shows the Passwords page, and redraws the page when the vault
/// changes. A change hides the revealed password, and drops an edit of a login that went. Leaving
/// the page hides the password and drops the edit and any question to the device owner for it.
/// Returns whether the page changed.
fn poll_settings(state: &mut AppState) -> bool {
    let Some(service) = state
        .passwords()
        .filter(|_| showing_password_settings(state))
    else {
        let left = state.password_page_revision.take().is_some();
        state.revealed_password = None;
        state.password_edit = None;
        state.password_auth_error = None;
        auth::forget_settings_question(state);
        return left;
    };
    // Also once a clear of an unreadable vault closed it, so the page doesn't wait on "Opening".
    if state.password_page_revision.is_none() || service.status() == PasswordStatus::Closed {
        service.open();
    }
    let revision = service.revision();
    if state.password_page_revision == Some(revision) {
        return false;
    }
    state.password_page_revision = Some(revision);
    state.revealed_password = None;
    if let Some(edit) = &state.password_edit
        && service.read(|vault| vault.logins().iter().any(|login| login.id == edit.id))
            == Some(false)
    {
        state.password_edit = None;
    }
    true
}

/// Whether the active tab shows Settings' Passwords page, rather than another page or search
/// results.
fn showing_password_settings(state: &AppState) -> bool {
    state.browser.active_tab().is_some_and(|tab| {
        tab.internal.as_ref().and_then(InternalRoute::page) == Some(InternalPage::Settings)
    }) && state.settings_category() == PASSWORD_SETTINGS
        && state.settings_search.text.trim().is_empty()
}

/// Keeps the key button's knowledge of the active site current, opens the fill menu for a login
/// field that took the focus and closes it once its field, page or tab goes. Returns whether
/// anything the window draws changed.
fn poll_logins(
    state: &mut AppState,
    polled: &mut Polled,
    focused: Option<&str>,
    enabled: bool,
) -> bool {
    let fields = std::mem::take(&mut polled.login_fields);
    let before = (menu_shape(state), state.site_logins.any);
    let Some(service) = state.passwords().filter(|_| enabled) else {
        // A private window, one without storage, or the password manager turned off never fills.
        state.login_menu = None;
        state.site_logins = SiteLogins::default();
        return before != (menu_shape(state), state.site_logins.any);
    };
    refresh_site(state, &service);
    for (tab, field) in fields {
        match field {
            Some(field) => focus_field(state, &service, tab, field),
            None => {
                if state
                    .login_menu
                    .as_ref()
                    .is_some_and(|menu| menu.tab == tab && menu.anchor != LoginAnchor::KeyButton)
                {
                    state.login_menu = None;
                }
                if state
                    .site_logins
                    .waiting
                    .as_ref()
                    .is_some_and(|(waiting, _)| *waiting == tab)
                {
                    state.site_logins.waiting = None;
                }
            }
        }
    }
    match service.status() {
        PasswordStatus::Ready => {
            if let Some((tab, field)) = state.site_logins.waiting.take() {
                focus_field(state, &service, tab, field);
            }
        }
        PasswordStatus::Unavailable(_) | PasswordStatus::Unreadable(_) | PasswordStatus::InUse => {
            state.site_logins.waiting = None;
        }
        PasswordStatus::Closed | PasswordStatus::Opening => {}
    }
    close_stale_menu(state, &service);
    follow_focus(state, focused);
    before != (menu_shape(state), state.site_logins.any)
}

/// Asks the vault, when the active tab, its page or the vault changed, whether the active site
/// has saved logins, so the key button can offer them. A web page opens the vault only when a
/// vault file exists: without saved passwords there is nothing to offer, and the credential store
/// isn't asked. The answer comes once the vault is open.
fn refresh_site(state: &mut AppState, service: &PasswordService) {
    let (tab, page) = state.browser.active_tab().map_or((None, ""), |tab| {
        (Some(tab.id()), tab.committed_url.as_str())
    });
    let site = &state.site_logins;
    if site.tab == tab && site.page == page && site.revision == service.revision() {
        return;
    }
    let origin = PermissionStore::origin(page);
    if origin.is_some() {
        service.open_if_saved();
    }
    let any = origin
        .and_then(|origin| service.read(|vault| vault.logins_for(&origin).next().is_some()))
        .unwrap_or(false);
    let page = page.to_owned();
    let site = &mut state.site_logins;
    site.tab = tab;
    site.page = page;
    site.revision = service.revision();
    site.any = any;
}

/// Opens the menu under a login field that took the focus, when its tab takes input, its
/// document has the tab's own origin, that origin has saved logins and is reached over `https`.
/// On a plain `http` page the key button still offers them, but nothing opens by itself.
fn focus_field(state: &mut AppState, service: &PasswordService, tab: TabId, field: LoginField) {
    state.site_logins.waiting = None;
    if state.browser.input_page() != Some(tab) || fill_blocked(state) {
        return;
    }
    let Some(page) = state.browser.page(tab) else {
        return;
    };
    if tab_origin(page).as_deref() != Some(field.origin.as_str()) {
        return;
    }
    let Some(rect) = field_rect(page, field.rect, state.browser.scale()) else {
        return;
    };
    let url = page.url.clone();
    service.open();
    if !field.origin.starts_with("https://") {
        return;
    }
    match service.read(|vault| vault.logins_for(&field.origin).next().is_some()) {
        Some(true) => {
            state.login_menu = Some(LoginMenu {
                tab,
                origin: field.origin,
                anchor: LoginAnchor::Field(rect),
                url,
                page_focused: false,
                opened: Instant::now(),
            });
        }
        Some(false) => {}
        // The vault is still opening; the field waits for it.
        None => state.site_logins.waiting = Some((tab, field)),
    }
}

/// Closes the menu once its tab is gone or no longer shown, its page left its origin, the page
/// under a field changed address, its site has no saved logins any more, or a picker or the save
/// popover took over.
fn close_stale_menu(state: &mut AppState, service: &PasswordService) {
    let Some(menu) = &state.login_menu else {
        return;
    };
    let shown = match menu.anchor {
        LoginAnchor::Field(_) => state.browser.input_page(),
        LoginAnchor::KeyButton => state.browser.active_tab().map(Tab::id),
    };
    let keep = shown == Some(menu.tab)
        && state.browser.page(menu.tab).is_some_and(|tab| {
            tab_origin(tab).as_deref() == Some(&menu.origin)
                && (menu.anchor == LoginAnchor::KeyButton || tab.url == menu.url)
        })
        && service.read(|vault| vault.logins_for(&menu.origin).next().is_some()) == Some(true)
        && !fill_blocked(state);
    if !keep {
        state.login_menu = None;
    }
}

/// Closes the menu under a field once the focus moves from the page to the browser's own
/// controls, such as the address field. The menu opens by itself and has no scrim, so this is how
/// a press elsewhere in the window dismisses it; a press on the page blurs the field instead.
fn follow_focus(state: &mut AppState, focused: Option<&str>) {
    let page = crate::ui::viewport::page_focus_key(&state.browser);
    let Some(menu) = state
        .login_menu
        .as_mut()
        .filter(|menu| matches!(menu.anchor, LoginAnchor::Field(_)))
    else {
        return;
    };
    if focused == Some(page) {
        menu.page_focused = true;
    } else if menu.page_focused
        && !focused.is_some_and(|key| key.starts_with(crate::ui::passwords::FILL_MENU))
    {
        state.login_menu = None;
    }
}

/// The form picker and an open save popover come first: no fill menu while either shows.
fn fill_blocked(state: &AppState) -> bool {
    state.form_picker.is_some()
        || state
            .browser
            .input_page()
            .and_then(|tab| state.password_offer(tab))
            .is_some_and(|offer| offer.open)
}

/// The origin of the document the tab shows, once Ladybird has committed it.
fn tab_origin(tab: &Tab) -> Option<String> {
    PermissionStore::origin(&tab.committed_url)
}

/// The field's box, which the web content process reports, clipped to the view and turned from
/// device into logical pixels. `None` for a box with no area inside the view.
fn field_rect(page: &Tab, [x, y, width, height]: [i32; 4], scale: f32) -> Option<[f32; 4]> {
    let (view_width, view_height, _) = page.engine.viewport?;
    if width <= 0 || height <= 0 || scale <= 0.0 {
        return None;
    }
    let clip = |start: i32, extent: i32, bound: i32| {
        let bound = i64::from(bound.max(0));
        let start = i64::from(start);
        let end = start + i64::from(extent);
        (start.clamp(0, bound), end.clamp(0, bound))
    };
    let (left, right) = clip(x, width, view_width);
    let (top, bottom) = clip(y, height, view_height);
    if right <= left || bottom <= top {
        return None;
    }
    Some([left, top, right - left, bottom - top].map(|value| value as f32 / scale))
}

/// What of the menu the window draws, to tell whether a poll changed it.
fn menu_shape(state: &AppState) -> Option<(TabId, LoginAnchor)> {
    state
        .login_menu
        .as_ref()
        .map(|menu| (menu.tab, menu.anchor))
}

/// Settles waiting offers once the vault is open: what to offer, or nothing. An offer whose
/// username was edited is decided again. A vault that can't open drops them quietly; Settings
/// says why.
fn decide(state: &mut AppState, service: &PasswordService) {
    match service.status() {
        PasswordStatus::Closed | PasswordStatus::Opening => {}
        PasswordStatus::Unavailable(_) | PasswordStatus::Unreadable(_) | PasswordStatus::InUse => {
            state.password_offers.retain(|offer| offer.decided);
        }
        PasswordStatus::Ready => {
            let offers = &mut state.password_offers;
            let choices: Option<Vec<SaveOffer>> = service.read(|vault| {
                offers
                    .iter()
                    .map(|offer| {
                        if offer.decided && offer.decided_for == offer.username.text {
                            offer
                                .update
                                .map_or(SaveOffer::Save, |id| SaveOffer::Update { id })
                        } else {
                            offer.decide_in(vault)
                        }
                    })
                    .collect()
            });
            // Not ready any more since the status was read: decide on a later poll.
            let Some(choices) = choices else {
                return;
            };
            let mut choices = choices.into_iter();
            offers.retain_mut(|offer| {
                let choice = choices.next().unwrap_or(SaveOffer::Nothing);
                let first = !offer.decided;
                if first {
                    offer.shown = Instant::now();
                }
                offer.decided = true;
                offer.decided_for.clone_from(&offer.username.text);
                match choice {
                    SaveOffer::Save => offer.update = None,
                    SaveOffer::Update { id } => offer.update = Some(id),
                    // Nothing to save for what the form sent; an edited username that matches a
                    // saved login still lets the person save it as typed.
                    SaveOffer::Nothing if first => return false,
                    SaveOffer::Nothing => offer.update = None,
                }
                true
            });
        }
    }
}

/// What of the offers the window draws, to tell whether a poll changed them.
fn offer_shape(state: &AppState) -> Vec<(TabId, bool, bool, Option<u64>)> {
    state
        .password_offers
        .iter()
        .map(|offer| (offer.tab, offer.decided, offer.open, offer.update))
        .collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
