// SPDX-License-Identifier: GPL-3.0-only

//! The Site Control Centre as a Rune popover below the URL bar.

use elaris_ui::{Cx, El, el, icon};

use super::content::shell;
use super::{Panel, content};
use crate::app::AppState;
use crate::site_controls::SiteControlPresentation;
use crate::ui::icons;
use crate::ui::site_control_style as design;
use crate::ui::theme::{self, Theme};

pub(crate) fn view(
    state: &AppState,
    cx: &Cx<AppState>,
    theme: &Theme,
    layer: &mut Vec<El>,
    reduced_motion: bool,
) {
    if !state.site_permissions_open {
        return;
    }
    let presentation = SiteControlPresentation::from_state(state);
    let anchor = state.site_controls_anchor.unwrap_or([
        state.sidebar.width - 38.0,
        theme::HEADER_HEIGHT + theme::FIELD_HEIGHT,
        22.0,
        22.0,
    ]);
    let center = anchor[0] + anchor[2] / 2.0;
    let x = (center - design::WIDTH / 2.0).max(10.0);
    let x = if state.toolbar_address_bar() {
        x.min(
            cx.layout_size("window")
                .map_or(x, |size| (size[0] - design::WIDTH - 10.0).max(10.0)),
        )
    } else {
        x
    };
    let arrow_y = anchor[1] + anchor[3] - 1.0;
    let y = arrow_y + 8.0;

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
            .absolute(
                if state.toolbar_address_bar() {
                    center - 10.0
                } else {
                    x + design::WIDTH / 2.0 - 10.0
                },
                arrow_y,
            )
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
        let site = SiteControlPresentation::from_state(state);
        state.apply_site_control(event, &site, tx);
    });
    layer.push(shell(theme, reduced_motion, content).absolute(x, y));
}
