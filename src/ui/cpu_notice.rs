// SPDX-License-Identifier: GPL-3.0-only

//! The notice that pages are painted on the CPU because the GPU path failed (Linux, when Vulkan
//! does not start). It sits over the page's bottom-left corner until the user closes it.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, icon, row, text};

use crate::app::AppState;
use crate::ui::components::controls::icon_button;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

const MESSAGE: &str = "Pages are painted on the CPU because the GPU could not be used. \
    Scrolling and animation may be slower.";

/// Whether the notice is up: the engine fell back to the CPU and the user has not closed it.
fn shown(state: &AppState) -> bool {
    crate::engine::cpu_fallback() && !state.cpu_notice_dismissed
}

pub(super) fn view(
    state: &AppState,
    theme: &Theme,
    origin: [f32; 2],
    window_width: f32,
) -> Option<El> {
    if !shown(state) {
        return None;
    }
    let width = theme::CPU_NOTICE_WIDTH
        .min((window_width - origin[0] - theme::CPU_NOTICE_INSET * 2.0).max(0.0));
    Some(
        row()
            .key("cpu-notice")
            .pin(
                Some(origin[0] + theme::CPU_NOTICE_INSET),
                None,
                None,
                Some(theme::CPU_NOTICE_INSET),
            )
            .w(width)
            .px(space::S3)
            .py(space::S2)
            .gap(space::S2)
            .center_y()
            .radius(theme::FIND_RADIUS)
            .fill(theme.overlay_panel)
            .border(theme::OMNIBOX_BORDER_WIDTH, theme.overlay_border)
            .shadow(
                theme::TOAST_SHADOW_Y,
                theme::TOAST_SHADOW_BLUR,
                theme.overlay_shadow,
            )
            .role("status")
            .label(MESSAGE)
            .child(icon(&icons::INFO, theme::ICON).color(theme.text_muted))
            .child(
                text(MESSAGE)
                    .font(type_::LABEL)
                    .color(theme.text_muted)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                icon_button(
                    "cpu-notice-close",
                    "Close notice",
                    &icons::CLOSE,
                    theme::FIND_BUTTON,
                    theme,
                )
                .on_press(|state: &mut AppState| state.cpu_notice_dismissed = true),
            ),
    )
}
