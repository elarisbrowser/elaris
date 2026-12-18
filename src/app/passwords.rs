// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins for a window: its profile's password service, never in a private window, the
//! offer to save or update a login a tab submitted, and the menu of saved logins to fill.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use elaris::engine_api::LoginField;
use elaris::passwords::{SaveOffer, Secret, Vault};
use elaris_core::permissions::PermissionStore;
use elaris_ui::{TextEdit, Tx};

use super::AppState;
use crate::browser::Polled;
use crate::engine::ViewCommand;
use crate::password_service::{PasswordService, PasswordStatus};
use crate::tab::{Tab, TabId};
use crate::toast::Toast;
use crate::ui::icons;
use elaris_session::internal::{InternalPage, InternalRoute};

/// The Settings category that lists saved logins.
const PASSWORD_SETTINGS: &str = "settings-passwords";

/// A login a tab submitted that the person may save. It stays through the tab's navigations, since
/// a submit usually navigates, and goes with the tab, a new submit or the person's answer.
pub(crate) struct PasswordOffer {
    pub(crate) tab: TabId,
    /// The submitting document's origin, which the login is saved for.
    pub(crate) origin: String,
    /// What the form sent, which the person may correct before saving.
    pub(crate) username: TextEdit,
    pub(crate) password: Secret,
    /// The saved login whose password changed, when the offer is to update it.
    pub(crate) update: Option<u64>,
    /// Whether the popover shows; closing it keeps the offer behind the key button.
    pub(crate) open: bool,
    /// False until the vault has opened and decided what to offer; nothing shows until then.
    pub(crate) decided: bool,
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
    /// Saving is off, for the reason given.
    Unavailable(String),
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

/// How long a copied password stays on the clipboard.
const COPY_CLEARS_AFTER: Duration = Duration::from_secs(30);

/// What Settings does with a saved password once the device owner has authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PasswordAction {
    Reveal,
    Copy,
}

impl PasswordAction {
    /// Why the system's prompt asks, after "Elaris is trying to".
    fn reason(self) -> &'static str {
        match self {
            Self::Reveal => "reveal a saved password",
            Self::Copy => "copy a saved password",
        }
    }
}

/// A reveal or copy waiting for the device owner's answer, which the system gives on a thread of
/// its own and the next poll takes.
pub(crate) struct PasswordAuth {
    action: PasswordAction,
    id: u64,
    answer: Arc<OnceLock<bool>>,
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
            PasswordStatus::Ready => {}
        }
        let revealed = self.revealed_password;
        service
            .read(|vault| {
                let mut logins: Vec<_> = vault
                    .logins()
                    .iter()
                    .map(|login| SavedLogin {
                        id: login.id,
                        origin: login.origin.clone(),
                        username: login.username.clone(),
                        revealed: (revealed == Some(login.id)).then(|| login.password.clone()),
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

    /// Shows the saved login's password in its row once the device owner authenticates, or hides
    /// it again. One shows at a time.
    pub(crate) fn reveal_password(&mut self, id: u64) {
        if self.revealed_password == Some(id) {
            self.revealed_password = None;
            return;
        }
        if !self.has_login(id) {
            self.revealed_password = None;
            return;
        }
        if self.authenticated(PasswordAction::Reveal, id) {
            self.revealed_password = Some(id);
        }
    }

    /// Copies the saved login's password once the device owner authenticates. See
    /// [`copy_password_now`](Self::copy_password_now).
    pub(crate) fn copy_password(&mut self, id: u64, tx: &mut Tx) {
        if self.has_login(id) && self.authenticated(PasswordAction::Copy, id) {
            self.copy_password_now(id, tx);
        }
    }

    /// Whether the vault is open and holds the saved login.
    fn has_login(&self, id: u64) -> bool {
        self.passwords()
            .and_then(|service| service.read(|vault| vault.logins().iter().any(|l| l.id == id)))
            .unwrap_or(false)
    }

    /// Asks the device owner before `action` on login `id`, and returns whether they already
    /// answered yes. A later answer waits for [`poll_auth`]. While one question waits, another
    /// press asks nothing and does nothing.
    fn authenticated(&mut self, action: PasswordAction, id: u64) -> bool {
        if self.pending_password_auth.is_some() {
            return false;
        }
        let answer = Arc::new(OnceLock::new());
        let reply = Arc::clone(&answer);
        crate::platform::local_auth::authenticate(action.reason(), move |approved| {
            if reply.set(approved).is_ok() {
                crate::engine::wake_all_windows();
            }
        });
        if let Some(&approved) = answer.get() {
            return approved;
        }
        self.pending_password_auth = Some(PasswordAuth { action, id, answer });
        false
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
                        .map(|login| login.password.clone())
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

    /// Opens the form that changes the saved login's username or password.
    pub(crate) fn start_password_edit(&mut self, id: u64) {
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
        service.change(move |vault| {
            // Checked again here: another window may have saved the username since.
            if username_taken(vault, id, &username) {
                return;
            }
            let Some(password) = password.or_else(|| {
                vault
                    .logins()
                    .iter()
                    .find(|login| login.id == id)
                    .map(|login| login.password.clone())
            }) else {
                return;
            };
            vault.edit(id, &username, password, now_ms());
        });
    }

    /// Removes the saved login, with a toast whose Undo puts it back. Only the toast keeps the
    /// removed login, so its password goes once the toast does.
    pub(crate) fn delete_password(&mut self, id: u64, tx: &mut Tx) {
        if self.revealed_password == Some(id) {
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
        service.change(move |vault| {
            vault.delete(id);
        });
        let Some(removed) = removed else {
            return;
        };
        let host = PermissionStore::host(&removed.origin).unwrap_or_else(|| removed.origin.clone());
        let detail = if removed.username.is_empty() {
            host
        } else {
            format!("{} on {host}", removed.username)
        };
        let toast = Toast::new("Deleted password")
            .icon(&icons::PASSKEY)
            .detail(detail)
            .action("Undo", move |state: &mut AppState, _| {
                if let Some(service) = state.passwords() {
                    service.change(move |vault| {
                        vault.restore(removed);
                    });
                }
            });
        self.toasts.show(tx, toast);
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
            service.change(move |vault| {
                vault.forget_never(&origin);
            });
        }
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
    /// The origin's host, without scheme or port, as the popover names the site.
    pub(crate) fn host(&self) -> String {
        PermissionStore::host(&self.origin).unwrap_or_else(|| self.origin.clone())
    }

    /// The offer the person can see on `tab`.
    fn shown_on(&self, tab: TabId) -> bool {
        self.decided && self.tab == tab
    }
}

impl AppState {
    /// Fills the chosen login into the menu's tab and closes the menu. Refuses, and fills nothing,
    /// unless the login belongs to the menu's origin and the tab still shows that origin. Returns
    /// whether it sent the login, after which focus belongs back on the page.
    pub(crate) fn fill_login(&mut self, id: u64) -> bool {
        let Some(menu) = self.login_menu.take() else {
            return false;
        };
        let Some(service) = self.passwords() else {
            return false;
        };
        if self.browser.page(menu.tab).and_then(tab_origin).as_deref() != Some(&menu.origin) {
            return false;
        }
        let login = service
            .read(|vault| {
                vault
                    .logins_for(&menu.origin)
                    .find(|login| login.id == id)
                    .map(|login| (Secret::new(login.username.clone()), login.password.clone()))
            })
            .flatten();
        let Some((username, password)) = login else {
            return false;
        };
        self.browser.send(
            menu.tab,
            ViewCommand::FillLogin {
                origin: menu.origin,
                username,
                password,
            },
        );
        true
    }

    /// Whether the key button offers the active tab's saved logins. Never in a private window.
    pub(crate) fn active_site_has_logins(&self) -> bool {
        let site = &self.site_logins;
        !self.browser.private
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
        });
    }

    /// The key button's press: the offer's popover when the active tab has an offer, otherwise
    /// the menu of the site's saved logins.
    pub(crate) fn press_password_key(&mut self) {
        if self.active_password_offer().is_some() {
            self.login_menu = None;
            self.toggle_password_popover();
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
        Some(profile.shared().passwords(profile.paths(), profile.id()))
    }

    /// The decided offer for the active tab, which the key button and its popover show.
    pub(crate) fn active_password_offer(&self) -> Option<&PasswordOffer> {
        if self.browser.private {
            return None;
        }
        let tab = self.browser.active_tab()?.id();
        self.password_offer
            .as_ref()
            .filter(|offer| offer.shown_on(tab))
    }

    /// Saves the offered login under the username as the person left it, then drops the offer.
    pub(crate) fn accept_password_offer(&mut self) {
        let Some(offer) = self.password_offer.take() else {
            return;
        };
        let Some(service) = self.passwords() else {
            return;
        };
        let PasswordOffer {
            origin,
            username,
            password,
            ..
        } = offer;
        let username = username.text.clone();
        service.change(move |vault| {
            vault.save(&origin, &username, password, now_ms());
        });
    }

    /// Adds the offer's site to the never list, then drops the offer.
    pub(crate) fn never_for_offer(&mut self) {
        let Some(offer) = self.password_offer.take() else {
            return;
        };
        if let Some(service) = self.passwords() {
            service.change(move |vault| vault.never(&offer.origin));
        }
    }

    /// The offer's username, which the popover's text field edits. See [`discarded_edit`].
    pub(crate) fn offer_username_edit(&mut self) -> &mut TextEdit {
        match self.password_offer.as_mut() {
            Some(offer) => &mut offer.username,
            None => discarded_edit(&mut self.password_discarded_edit),
        }
    }

    /// Drops the offer without saving anything.
    pub(crate) fn dismiss_password_offer(&mut self) {
        self.password_offer = None;
    }

    /// Opens or closes the popover of the active tab's offer, which stays behind the key button.
    pub(crate) fn toggle_password_popover(&mut self) {
        let Some(tab) = self.browser.active_tab().map(crate::tab::Tab::id) else {
            return;
        };
        if let Some(offer) = self
            .password_offer
            .as_mut()
            .filter(|offer| offer.shown_on(tab))
        {
            offer.open = !offer.open;
        }
    }

    /// Closes the popover and keeps the offer behind the key button.
    pub(crate) fn close_password_popover(&mut self) {
        if let Some(offer) = &mut self.password_offer {
            offer.open = false;
        }
    }
}

/// Turns this frame's login submits into an offer, and decides a waiting one once the vault is
/// open, and keeps the fill menu in step with the page. `focused` is the key of the element with
/// the keyboard focus. Returns whether either changed.
pub(super) fn poll(state: &mut AppState, polled: &mut Polled, focused: Option<&str>) -> bool {
    if !state.password_discarded_edit.text.is_empty() {
        state.password_discarded_edit = TextEdit::default().secure();
    }
    let submitted = std::mem::take(&mut polled.logins_submitted);
    let submits = !submitted.is_empty();
    let before = offer_shape(state);
    match state.passwords() {
        // A private window or one without storage never offers.
        None => state.password_offer = None,
        Some(service) => {
            if state
                .password_offer
                .as_ref()
                .is_some_and(|offer| state.browser.tab(offer.tab).is_none())
            {
                state.password_offer = None;
            }
            for (tab, login) in submitted {
                if state.browser.tab(tab).is_none() {
                    continue;
                }
                service.open();
                state.password_offer = Some(PasswordOffer {
                    tab,
                    origin: login.origin,
                    username: TextEdit::new(login.username),
                    password: login.password,
                    update: None,
                    open: true,
                    decided: false,
                });
            }
            decide(state, &service);
        }
    }
    let logins_changed = poll_logins(state, polled, focused);
    let settings_changed = poll_settings(state);
    submits || before != offer_shape(state) || logins_changed || settings_changed
}

/// Opens the vault once Settings shows the Passwords page, and redraws the page when the vault
/// changes. A change hides the revealed password, and drops an edit of a login that went. Leaving
/// the page hides the password and drops the edit. Returns whether the page changed.
fn poll_settings(state: &mut AppState) -> bool {
    let Some(service) = state
        .passwords()
        .filter(|_| showing_password_settings(state))
    else {
        let left = state.password_page_revision.take().is_some();
        state.revealed_password = None;
        state.password_edit = None;
        state.pending_password_auth = None;
        return left;
    };
    if state.password_page_revision.is_none() {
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

/// Runs the reveal or copy the device owner just approved, unless Settings left the Passwords
/// page or the login went while they were asked. Returns whether it ran.
pub(super) fn poll_auth(state: &mut AppState, tx: &mut Tx) -> bool {
    if state
        .pending_password_auth
        .as_ref()
        .is_none_or(|auth| auth.answer.get().is_none())
    {
        return false;
    }
    let Some(PasswordAuth { action, id, answer }) = state.pending_password_auth.take() else {
        return false;
    };
    if answer.get() != Some(&true) || !showing_password_settings(state) || !state.has_login(id) {
        return false;
    }
    match action {
        PasswordAction::Reveal => state.revealed_password = Some(id),
        PasswordAction::Copy => state.copy_password_now(id, tx),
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
fn poll_logins(state: &mut AppState, polled: &mut Polled, focused: Option<&str>) -> bool {
    let fields = std::mem::take(&mut polled.login_fields);
    let before = (menu_shape(state), state.site_logins.any);
    let Some(service) = state.passwords() else {
        // A private window or one without storage never fills.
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
        PasswordStatus::Unavailable(_) => state.site_logins.waiting = None,
        PasswordStatus::Closed | PasswordStatus::Opening => {}
    }
    close_stale_menu(state, &service);
    follow_focus(state, focused);
    before != (menu_shape(state), state.site_logins.any)
}

/// Asks the vault, when the active tab, its page or the vault changed, whether the active site
/// has saved logins. A page of a web origin opens the vault, so the answer comes once it loads.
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
        service.open();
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
/// document has the tab's own origin and that origin has saved logins.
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
    match service.read(|vault| vault.logins_for(&field.origin).next().is_some()) {
        Some(true) => {
            state.login_menu = Some(LoginMenu {
                tab,
                origin: field.origin,
                anchor: LoginAnchor::Field(rect),
                url,
                page_focused: false,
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
            .active_password_offer()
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

/// Settles a waiting offer once the vault is open: what to offer, or nothing. An unavailable
/// vault drops it quietly; Settings says why.
fn decide(state: &mut AppState, service: &PasswordService) {
    let Some(offer) = state.password_offer.as_mut().filter(|offer| !offer.decided) else {
        return;
    };
    match service.status() {
        PasswordStatus::Closed | PasswordStatus::Opening => {}
        PasswordStatus::Unavailable(_) => state.password_offer = None,
        PasswordStatus::Ready => {
            let choice = service
                .read(|vault| vault.decide(&offer.origin, &offer.username.text, &offer.password));
            match choice {
                Some(SaveOffer::Save) => offer.decided = true,
                Some(SaveOffer::Update { id }) => {
                    offer.update = Some(id);
                    offer.decided = true;
                }
                // Not ready any more since the status was read: decide on a later poll.
                None => {}
                Some(SaveOffer::Nothing) => state.password_offer = None,
            }
        }
    }
}

/// What of the offer the window draws, to tell whether a poll changed it.
fn offer_shape(state: &AppState) -> Option<(TabId, bool, bool, Option<u64>)> {
    state
        .password_offer
        .as_ref()
        .map(|offer| (offer.tab, offer.decided, offer.open, offer.update))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
