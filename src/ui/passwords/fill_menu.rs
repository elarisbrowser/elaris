// SPDX-License-Identifier: GPL-3.0-only

//! The menu of a site's saved logins: under the focused login field, or from the key button. Each
//! row names a username; the password stays in the vault until the person chooses its login.

use elaris_ui::{El, Tx, el};

use crate::app::{AppState, LoginAnchor};
use crate::ui::components::menu::{Menu, MenuItem};
use crate::ui::icons;
use crate::ui::theme::{self, Theme};
use crate::ui::viewport;

/// Stands in for every password, whatever its length.
pub(crate) const MASK: &str = "••••••••";
/// Names a login saved without a username.
pub(crate) const NO_USERNAME: &str = "No username";
const MANAGE: &str = "Manage passwords";
const PASSWORD_SETTINGS: &str = "elaris://settings/passwords";
/// The menu under a field; its panel and rows have keys that start with this.
pub(crate) const KEY: &str = "password-fill";
pub(super) const KEY_MENU: &str = "password-logins";

/// Heads the menu on a plain `http` site.
const INSECURE: &str = "Not secure: others on the network can see what you send";

/// The rows for `logins`, by id and username, then the way to the saved passwords. The hint's
/// mask stays out of the accessibility tree, as every menu hint does: a row reads as its username.
/// An `insecure` site's menu says so first.
pub(super) fn menu(key: &str, logins: &[(u64, String)], insecure: bool) -> Menu {
    let mut menu = Menu::new(key);
    if insecure {
        menu = menu.group_label(INSECURE);
    }
    for (id, username) in logins {
        let id = *id;
        menu = menu.item(
            MenuItem::new(if username.is_empty() {
                NO_USERNAME
            } else {
                username
            })
            .icon(&icons::PERSON)
            .hint(MASK)
            .on_select_tx(move |state: &mut AppState, tx| {
                // Focus goes back to the page once the login is sent.
                state.fill_login(id, tx);
            }),
        );
    }
    menu.separator().item(
        MenuItem::new(MANAGE)
            .icon(&icons::SETTINGS)
            .on_select_tx(manage_passwords),
    )
}

/// The menu under the focused login field, in the window's page overlays.
pub(crate) fn view(
    state: &AppState,
    theme: &Theme,
    overlays: &mut Vec<El>,
    reduced_motion: bool,
    window_height: f32,
) {
    let Some(menu) = &state.login_menu else {
        return;
    };
    let LoginAnchor::Field([x, y, width, height]) = menu.anchor else {
        return;
    };
    let logins = state.login_menu_rows();
    if logins.is_empty() {
        return;
    }
    let window_point = |point: [f32; 2]| {
        crate::ui::peek::page_point(state, point, reduced_motion).unwrap_or_else(|| {
            let [left, top] = viewport::page_origin(state);
            [left + point[0], top + point[1]]
        })
    };
    let [left, top] = window_point([x, y]);
    let [right, bottom] = window_point([x + width, y + height]);
    let width = right - left;
    self::menu(KEY, &logins, state.login_menu_insecure())
        .trigger(el())
        .beside([left, top, width, bottom - top], window_height)
        .min_width(width.clamp(theme::MENU_MIN_WIDTH, theme::FILL_MENU_MAX_WIDTH))
        .open(true)
        // No `on_close`: its scrim would make the menu modal, and the menu opens by itself on
        // focus, so the next press on the page must reach the page. Blur, navigation, Escape and
        // focus moving to the browser's own controls close it instead.
        .build(state, theme, overlays);
}

/// Closes the login menu, as Escape does. Returns whether one was open.
pub(crate) fn cancel(state: &mut AppState) -> bool {
    state.login_menu.take().is_some()
}

/// Shows the saved passwords in Settings, in the window's Settings tab.
fn manage_passwords(state: &mut AppState, tx: &mut Tx) {
    state.login_menu = None;
    crate::app::open_settings(state, tx);
    let Some(tab) = state.browser.active_tab() else {
        return;
    };
    let id = tab.id();
    if let Some(route) = elaris_session::internal::InternalRoute::parse(PASSWORD_SETTINGS)
        && tab.url != route.address()
        && state.browser.navigate_internal(id, route).is_ok()
    {
        state.browser.mark_session_changed();
    }
}

/// The menu at rest with sample logins, for the gallery.
#[cfg(any(test, debug_assertions))]
pub(in crate::ui) fn sample(state: &AppState, theme: &Theme) -> El {
    let logins = [
        (1, "ada@example.com".to_owned()),
        (2, "grace@example.com".to_owned()),
    ];
    elaris_ui::row().child(menu("gallery-fill", &logins, false).sample(state, theme))
}
