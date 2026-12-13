// SPDX-License-Identifier: GPL-3.0-only

//! The element zapper's bar, where Find in Page opens, and the keys it takes from the page.

use elaris_ui::tok::type_;
use elaris_ui::{El, Key, KeyEvent, Spring, Transition, Tx, row, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
use crate::browser::{ZapperView, peek};
use crate::ui::components::widgets::block_pointer;
use crate::ui::find::button;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};
use crate::ui::viewport::page_focus_key;

pub(super) fn view(state: &AppState, theme: &Theme, reduced_motion: bool) -> Option<El> {
    let view = state.browser.zapper_view()?;
    let message = match &view {
        ZapperView::Pointing => "Click an element to hide it",
        ZapperView::Chosen { label, .. } => label,
        ZapperView::Hidden => "Element hidden",
    };
    let mut bar = block_pointer(row())
        .key("zapper-bar")
        .w_full()
        .max_w(theme::FIND_WIDTH)
        .h(theme::FIND_HEIGHT)
        .px(theme::FIND_PADDING)
        .gap(theme::FIND_GAP)
        .center_y()
        .radius(theme::FIND_RADIUS)
        .continuous_corners()
        .fill(theme.overlay_panel)
        .border(theme::OMNIBOX_BORDER_WIDTH, theme.overlay_border)
        .shadow(
            theme::FIND_SHADOW_Y,
            theme::FIND_SHADOW_BLUR,
            theme.overlay_shadow,
        )
        .preserve_focus_on_press(true)
        .role("group")
        .label("Hide element")
        .transition(theme::overlay_reveal(reduced_motion))
        .token_motion(if reduced_motion {
            Spring::NONE
        } else {
            theme::FIND_MOTION
        })
        .child(
            text(message)
                .key("zapper-message")
                .font(type_::LABEL)
                .color(theme.text)
                .single_line()
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0)
                .px(theme::FIND_PADDING)
                .role("status"),
        );
    let kit = theme.kit(theme.overlay_panel);
    let close = match view {
        ZapperView::Pointing => "Cancel",
        ZapperView::Chosen {
            wider,
            narrower,
            busy,
            ..
        } => {
            bar = bar
                .child(button(
                    "zapper-wider",
                    "Choose a larger element",
                    &icons::CHEVRON_UP,
                    theme,
                    !wider,
                    |state, tx| {
                        state.browser.zap_wider();
                        tx.instant();
                    },
                ))
                .child(button(
                    "zapper-narrower",
                    "Choose a smaller element",
                    &icons::CHEVRON_DOWN,
                    theme,
                    !narrower,
                    |state, tx| {
                        state.browser.zap_narrower();
                        tx.instant();
                    },
                ))
                .child(
                    Button::new("Hide")
                        .on_press_tx(|state: &mut AppState, tx| {
                            state.browser.zap();
                            // This button is about to go, and the page takes the keys again.
                            tx.focus(page_focus_key(&state.browser), false);
                        })
                        .build(&kit)
                        .key("zapper-hide")
                        .disabled(busy)
                        .preserve_focus_on_press(true),
                );
            "Cancel"
        }
        ZapperView::Hidden => {
            bar = bar.child(
                Button::new("Undo")
                    .variant(ButtonVariant::Neutral)
                    .on_press_tx(AppState::undo_zap)
                    .build(&kit)
                    .key("zapper-undo")
                    .shortcut_hint("cmd+z")
                    .preserve_focus_on_press(true),
            );
            "Close"
        }
    };
    bar = bar.child(button(
        "zapper-close",
        close,
        &icons::CLOSE,
        theme,
        false,
        AppState::close_zapper,
    ));

    let [x, y, width, height] = state.split_rect;
    let [x, y, width] = if state.browser.peek.is_some() {
        let panel = peek::geometry([width, height]);
        [x + panel.x, y + panel.y, panel.width]
    } else if let Some(split) = state.browser.displayed_split() {
        let [x, y, width, _] = split.pane_rect(state.split_rect, state.browser.focused_side());
        [x, y, width]
    } else {
        [x, y, width]
    };
    Some(
        row()
            .key("zapper-position")
            .pin(
                Some(x + theme::FIND_INSET),
                Some(y + theme::FIND_INSET),
                None,
                None,
            )
            .w((width - theme::FIND_INSET * 2.0).max(0.0))
            .h(theme::FIND_HEIGHT)
            .justify_end()
            .center_y()
            .transition(if reduced_motion {
                Transition::none()
            } else {
                Transition::opacity()
            })
            .child(bar),
    )
}

/// Takes the keys that steer the zapper while an element is being chosen, and those that undo a
/// hide or close the bar after one. Every other key then goes to the page.
pub(crate) fn key(state: &mut AppState, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if event.key == Key::Command('z') && mods.cmd && !mods.alt && !mods.shift {
        return undo(state, tx);
    }
    if mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    if event.key == Key::Escape && state.browser.zapper_view().is_some() {
        state.close_zapper(tx);
        return true;
    }
    if !state.browser.zapper_picking() {
        return false;
    }
    match event.key {
        Key::Up => state.browser.zap_wider(),
        Key::Down => state.browser.zap_narrower(),
        // A key still held from before must not confirm a choice.
        Key::Enter if tx.key_repeat() => {}
        Key::Enter => state.browser.zap(),
        _ => return false,
    }
    true
}

/// Undoes a hide from the keyboard, unless there is something newer on the page to undo.
pub(crate) fn undo(state: &mut AppState, tx: &mut Tx) -> bool {
    let undoes = state.browser.undo_key_zaps();
    if undoes {
        state.undo_zap(tx);
    }
    undoes
}
