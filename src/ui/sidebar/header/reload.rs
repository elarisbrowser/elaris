// SPDX-License-Identifier: GPL-3.0-only

//! The reload control shows a static reload or stop glyph depending on the active tab's state.

use elaris_ui::{El, icon};

use crate::app::AppState;
use crate::browser::Browser;
use crate::ui::components::controls;
use crate::ui::components::hover_highlight;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

use super::Navigate;

pub(super) fn button(state: &AppState, theme: &Theme) -> El {
    let tab = state.browser.active_tab();
    let loading = tab.is_some_and(|tab| tab.loading);
    let enabled = tab.is_some_and(|tab| !tab.is_internal());
    let (label, navigate): (&str, Navigate) = if loading {
        ("Stop loading", Browser::stop_loading)
    } else {
        ("Reload", Browser::reload)
    };
    let frame = controls::icon_button_frame("reload", label, theme::ICON_BUTTON, theme);
    let button = if enabled {
        hover_highlight::attach(frame, "reload", hover_highlight::Group::Controls)
            .on_press(move |state: &mut AppState| state.with_active_tab(navigate))
    } else {
        frame.disabled(true).opacity(theme.disabled_opacity)
    };
    let glyph = if loading {
        &icons::CLOSE
    } else {
        &icons::RELOAD
    };
    let inset = (theme::ICON_BUTTON - theme::ICON) / 2.0;
    button.child(
        icon(glyph, theme::ICON)
            .color(theme.icon)
            .absolute(inset, inset),
    )
}
