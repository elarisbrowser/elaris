// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins in the address field: the key button and the popover offering to save or update
//! a login the page submitted.

mod offer;

use elaris_ui::{Align, El, Side, icon};

#[cfg(any(test, debug_assertions))]
pub(in crate::ui) use offer::sample;
use offer::{body as offer_body, title as offer_title};

use crate::app::AppState;
use crate::ui::components::controls;
use crate::ui::components::hover_highlight;
use crate::ui::components::menu::Popover;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

pub(in crate::ui) const KEY_BUTTON: &str = "password-key";
const HELP: &str = "Passwords for this site";

/// The key in the address field, shown while the active tab has an offer to save a login. It
/// hosts the offer's popover and opens or closes it. Never in a private window.
pub(crate) fn key_button(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) -> Option<El> {
    let offer = state.active_password_offer()?;
    let trigger = hover_highlight::attach(
        controls::icon_button_frame(KEY_BUTTON, HELP, theme::ICON_BUTTON, theme).help(HELP),
    )
    .child(icon(&icons::PASSKEY, theme::ICON).color(if offer.open {
        theme.accent
    } else {
        theme.icon
    }))
    .on_press(|state: &mut AppState| state.toggle_password_popover());
    let popover = Popover::new("password-offer")
        .trigger(trigger)
        .title(offer_title(offer.update.is_some(), &offer.host()))
        .open(offer.open)
        .placement(Side::Bottom, Align::End)
        .on_close(|state: &mut AppState| state.close_password_popover());
    let popover = if offer.open {
        popover.child(offer_body(
            &offer.username,
            offer.update.is_some(),
            true,
            theme,
        ))
    } else {
        popover
    };
    Some(popover.build(state, theme, overlays))
}
