// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins for a window: its profile's password service, never in a private window, and the
//! offer to save or update a login a tab submitted.

use std::sync::Arc;

use elaris::passwords::{SaveOffer, Secret};
use elaris_core::permissions::PermissionStore;
use elaris_ui::TextEdit;

use super::AppState;
use crate::browser::Polled;
use crate::password_service::{PasswordService, PasswordStatus};
use crate::tab::TabId;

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
/// open. Returns whether the offer changed.
pub(super) fn poll(state: &mut AppState, polled: &mut Polled) -> bool {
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
    submits || before != offer_shape(state)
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
