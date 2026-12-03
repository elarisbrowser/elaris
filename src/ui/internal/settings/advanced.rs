// SPDX-License-Identifier: GPL-3.0-only

//! Window behaviour, platform extras and the configuration file.

use elaris_ui::tok::type_;
use elaris_ui::{El, col, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
#[cfg(elaris_ui = "linux")]
use crate::ui::components::menu::Dropdown;
#[cfg(any(elaris_ui = "macos", elaris_ui = "linux"))]
use crate::ui::components::widgets::switch_kit;
use crate::ui::components::widgets::{actions, row_title, setting};
use crate::ui::internal::PageContext;
use crate::ui::theme;

use super::section;

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    let mut sections = vec![configuration(cx)];
    // Platform sections lead the page; the configuration file closes it.
    #[cfg(elaris_ui = "linux")]
    sections.insert(0, window_frame(cx));
    #[cfg(elaris_ui = "macos")]
    sections.insert(0, dock_icon(cx));
    sections
}

#[cfg(elaris_ui = "macos")]
fn dock_icon(cx: &mut PageContext) -> El {
    let show_tag = elaris_ui_kit::Switch::new(cx.state.settings.show_dock_tag)
        .standard()
        .label("Show build tag")
        .hide_label()
        .on_toggle(|state: &mut AppState| state.set_show_dock_tag(!state.settings.show_dock_tag))
        .build(&switch_kit(&cx.kit));
    section(
        "Dock Icon",
        cx.theme,
        [setting(
            cx,
            "Show build tag",
            "Show the DEV or ALPHA label on the Elaris icon in the Dock.",
            show_tag,
        )],
    )
}

#[cfg(elaris_ui = "linux")]
fn window_frame(cx: &mut PageContext) -> El {
    use crate::app::LinuxDecorations;
    use elaris_core::settings::WindowDecorations;
    use elaris_ui_kit::Switch;

    let select = Dropdown::new("settings-window-frame", "Window frame")
        .options(WindowDecorations::ALL.map(|mode| (mode, mode.label())))
        .current(cx.state.settings.window_decorations)
        .open(cx.state.decorations_picker_open)
        .on_toggle(|state, _| state.decorations_picker_open = !state.decorations_picker_open)
        .on_close(|state| state.decorations_picker_open = false)
        .on_choose(|state, mode| {
            state.set_window_decorations(mode);
            state.decorations_picker_open = false;
        })
        .build(cx.state, cx.theme, cx.overlays);
    let description = match LinuxDecorations::override_setting() {
        Some(mode) => format!(
            "ELARIS_LINUX_DECORATIONS is set, so Elaris uses the {} frame.",
            mode.label().to_lowercase()
        ),
        None => "Automatic uses the system frame on tiling window managers, where Elaris \
                 disables hover reveal and hides its window controls. Navigation stays available. \
                 Changes apply after a restart."
            .to_owned(),
    };
    let rune_compositor = Switch::new(cx.state.settings.rune_compositor)
        .standard()
        .label("Draw pages in Rune")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_rune_compositor(!state.settings.rune_compositor)
        })
        .build(&switch_kit(&cx.kit));
    if cx.state.restart_notice {
        restart_notice(cx);
    }
    section(
        "Window",
        cx.theme,
        [
            setting(
                cx,
                "Draw pages in Rune",
                "Use Rune's GPU drawing path instead of a separate Wayland page layer. Applies immediately.",
                rune_compositor,
            ),
            setting(cx, "Window frame", &description, select),
        ],
    )
}

/// Tells the user the new frame needs a restart. Open windows keep the frame they opened with.
#[cfg(elaris_ui = "linux")]
fn restart_notice(cx: &mut PageContext) {
    use elaris_ui::tok::space;
    use elaris_ui_kit::Dialog;

    let kit = cx.theme.kit(cx.theme.overlay_panel);
    let dismiss = |state: &mut AppState| state.restart_notice = false;
    let ok = Button::new("OK")
        .variant(ButtonVariant::Neutral)
        .on_press(dismiss)
        .build(&kit)
        .key("restart-notice-ok")
        .autofocus();
    Dialog::new("restart-notice", "Restart to apply")
        .open(true)
        .fit()
        .width(theme::PAGE_DIALOG_WIDTH)
        .on_close(dismiss)
        .child(
            col()
                .w_full()
                .px(theme::PAGE_SECTION_GAP)
                .pb(theme::PAGE_SECTION_GAP)
                .gap(theme::PAGE_SECTION_GAP)
                .child(
                    text("Elaris will use the new window frame the next time it opens.")
                        .font(type_::BODY)
                        .color(cx.theme.text_muted)
                        .wrap(),
                )
                .child(
                    elaris_ui::row()
                        .w_full()
                        .gap(space::S2)
                        .justify_end()
                        .child(ok),
                ),
        )
        .build(&kit, cx.overlays);
}

fn configuration(cx: &mut PageContext) -> El {
    let open = Button::new("Open File")
        .variant(ButtonVariant::Neutral)
        .on_press(|state: &mut AppState| state.open_config_file())
        .build(&cx.kit);
    let reload = Button::new("Reload")
        .variant(ButtonVariant::GhostMuted)
        .on_press(|state: &mut AppState| state.reload_configuration())
        .build(&cx.kit);
    let file = setting(
        cx,
        "Configuration file",
        "Edit config.toml directly, then reload your changes here.",
        actions([open, reload]),
    );
    let issue = cx.state.configuration_issue.as_ref().map(|issue| {
        col()
            .key("configuration-issue")
            .w_full()
            .gap(theme::PAGE_ROW_COPY_GAP)
            .role("alert")
            .child(row_title("Configuration needs attention", cx.theme))
            .child(
                text(issue.clone())
                    .font(type_::BODY)
                    .color(cx.theme.text_muted)
                    .wrap_anywhere(),
            )
    });
    section(
        "Advanced Configuration",
        cx.theme,
        std::iter::once(file).chain(issue),
    )
}
