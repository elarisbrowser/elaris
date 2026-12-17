// SPDX-License-Identifier: GPL-3.0-only

//! The Site Control Centre as a Rune popover below the URL bar.

use elaris_ui::{Align, El, Side, el, icon};

use super::content::shell;
use super::{Panel, content};
use crate::app::AppState;
use crate::site_controls::SiteControlPresentation;
use crate::ui::icons;
use crate::ui::site_control_style as design;
use crate::ui::theme::Theme;

thread_local! {
    /// The page each window's panel was last drawn for, by window id, which its edits apply to.
    static SHOWN: std::cell::RefCell<std::collections::HashMap<u64, SiteControlPresentation>> =
        Default::default();
}

pub(crate) fn view(state: &AppState, theme: &Theme, layer: &mut Vec<El>, reduced_motion: bool) {
    if !state.site_permissions_open {
        return;
    }
    let presentation = SiteControlPresentation::from_state(state);
    SHOWN.with_borrow_mut(|shown| shown.insert(state.window_id, presentation.clone()));

    layer.push(
        el().key("site-controls-dismiss-area")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .on_press(|state: &mut AppState| state.site_permissions_open = false),
    );
    layer.push(
        icon(&icons::SITE_POPOVER_ARROW, design::WIDTH)
            .key("site-controls-arrow")
            .size(20.0, 10.0)
            .anchored("site-controls", Side::Bottom, Align::Center, -1.0)
            .color(theme.overlay_panel),
    );
    let panel = Panel {
        site: &presentation,
        page: state.site_controls_page,
        done: state.site_action_done.map(|(action, _)| action),
        theme,
        reduced: reduced_motion,
    };
    let content = content(&panel, |state: &mut AppState, event, tx| {
        let site = SHOWN
            .with_borrow(|shown| shown.get(&state.window_id).cloned())
            .unwrap_or_else(|| SiteControlPresentation::from_state(state));
        state.apply_site_control(event, &site, tx);
    });
    let scroll = elaris_ui_kit::popover::fit_scroll(content);
    layer.push(shell(theme, reduced_motion, scroll).anchored_fit(
        "site-controls",
        Side::Bottom,
        Align::Center,
        7.0,
    ));
}
