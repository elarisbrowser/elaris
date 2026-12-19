// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins in the address field and the page: the key button, the popover offering to save
//! or update a login the page submitted, and the menu of saved logins to fill.

mod auth_prompt;
mod fill_menu;
mod offer;

use elaris_ui::{Align, El, Side, icon};

pub(crate) use auth_prompt::view as auth_prompt;
pub(crate) use fill_menu::{KEY as FILL_MENU, MASK, NO_USERNAME, cancel, view as fill_menu};
use offer::{body as offer_body, title as offer_title};
#[cfg(any(test, debug_assertions))]
pub(in crate::ui) use {fill_menu::sample as fill_sample, offer::sample};

use crate::app::{AppState, LoginAnchor, PasswordOffer};
use crate::ui::components::controls;
use crate::ui::components::hover_highlight;
use crate::ui::components::menu::Popover;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

pub(in crate::ui) const KEY_BUTTON: &str = "password-key";
const HELP: &str = "Passwords for this site";
const PEEK_KEY_BUTTON: &str = "peek-password-key";
const PEEK_HELP: &str = "Save password";

/// The key in the address field, shown while the active tab has an offer to save a login or its
/// site has saved logins. It hosts the offer's popover, or else the menu of the site's logins, and
/// opens or closes it. Never in a private window.
pub(crate) fn key_button(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) -> Option<El> {
    let offer = state.active_password_offer();
    if offer.is_none() && !state.active_site_has_logins() {
        return None;
    }
    let menu_open = state
        .login_menu
        .as_ref()
        .is_some_and(|menu| menu.anchor == LoginAnchor::KeyButton);
    let open = offer.map_or(menu_open, |offer| offer.open);
    let trigger = hover_highlight::attach(
        controls::icon_button_frame(KEY_BUTTON, HELP, theme::ICON_BUTTON, theme).help(HELP),
    )
    .child(icon(&icons::PASSKEY, theme::ICON).color(if open { theme.accent } else { theme.icon }))
    .on_press(|state: &mut AppState| state.press_password_key());
    let Some(offer) = offer else {
        let logins = if menu_open {
            state.login_menu_rows()
        } else {
            Vec::new()
        };
        return Some(
            fill_menu::menu(fill_menu::KEY_MENU, &logins, state.login_menu_insecure())
                .trigger(trigger)
                .open(menu_open && !logins.is_empty())
                .placement(Side::Bottom, Align::End)
                .on_close(|state: &mut AppState| {
                    fill_menu::cancel(state);
                })
                .build(state, theme, overlays),
        );
    };
    Some(offer_popover(
        state,
        offer,
        trigger,
        Side::Bottom,
        theme,
        overlays,
    ))
}

/// The key beside Peek, shown while the page in Peek has an offer to save a login, which hosts
/// the offer's popover.
pub(crate) fn peek_key_button(
    state: &AppState,
    theme: &Theme,
    size: f32,
    overlays: &mut Vec<El>,
) -> Option<El> {
    let offer = state.peek_password_offer()?;
    let tab = offer.tab;
    let trigger =
        controls::floating_icon_button(PEEK_KEY_BUTTON, PEEK_HELP, &icons::PASSKEY, size, theme)
            .on_press(move |state: &mut AppState| state.toggle_password_popover(tab));
    Some(offer_popover(
        state,
        offer,
        trigger,
        Side::Right,
        theme,
        overlays,
    ))
}

/// The offer's popover on `trigger`. It opens by itself after a submit, so it has no scrim: the
/// next press on the page reaches the page and closes it, as Escape does, and the offer stays
/// behind its key.
fn offer_popover(
    state: &AppState,
    offer: &PasswordOffer,
    trigger: El,
    side: Side,
    theme: &Theme,
    overlays: &mut Vec<El>,
) -> El {
    let popover = Popover::new("password-offer")
        .trigger(trigger)
        .title(offer_title(offer.update.is_some(), offer.site()))
        .open(offer.open)
        .placement(
            side,
            if side == Side::Bottom {
                Align::End
            } else {
                Align::Start
            },
        );
    let popover = if offer.open {
        popover.child(offer_body(
            &offer.username,
            offer.update.is_some(),
            offer.insecure(),
            Some(offer.tab),
            theme,
        ))
    } else {
        popover
    };
    popover.build(state, theme, overlays)
}
