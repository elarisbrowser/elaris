// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins for a window: its profile's password service, never in a private window, the
//! offer to save or update a login a tab submitted, and the menu of saved logins to fill.

use std::sync::Arc;

use elaris::engine_api::LoginField;
use elaris::passwords::{SaveOffer, Secret};
use elaris_core::permissions::PermissionStore;
use elaris_ui::TextEdit;

use super::AppState;
use crate::browser::Polled;
use crate::engine::ViewCommand;
use crate::password_service::{PasswordService, PasswordStatus};
use crate::tab::{Tab, TabId};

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
                    .map(|login| (login.username.clone(), login.password.clone()))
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
    submits || before != offer_shape(state) || logins_changed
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
