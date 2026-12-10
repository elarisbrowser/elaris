// SPDX-License-Identifier: GPL-3.0-only

//! The omnibox input, with the scope chip that can lead it.

use crate::app::{self, AppState};
use crate::omnibox::{Scope, Suggestion};
use crate::ui::theme::{self, Theme};
use elaris_ui::tok::type_;
use elaris_ui::{El, SelectionStyle, Transition, icon, row, text, text_input};

/// Outside the default scope, a chip names the current scope and pops in before the input.
pub(super) fn leading(state: &AppState, theme: &Theme, reduced: bool) -> Option<El> {
    let (name, glyph) = match state.omnibox.scope {
        Scope::All => return None,
        Scope::Bookmarks => ("Bookmarks", &crate::ui::icons::STAR),
        Scope::Commands => ("Commands", &crate::ui::icons::KEYBOARD),
    };
    let toolbar = state.toolbar_address_bar();
    let height = if toolbar {
        theme::CLOSE_BUTTON
    } else {
        theme::OMNIBOX_SEARCH_BUTTON_HEIGHT
    };
    let radius = if toolbar {
        theme::TOOLBAR_CHIP_RADIUS
    } else {
        height / 2.0
    };
    Some(
        row()
            .key("omnibox-scope-chip")
            .h(height)
            .px(theme::OMNIBOX_SEARCH_BUTTON_PADDING)
            .gap(theme::OMNIBOX_SEARCH_BUTTON_GAP)
            .center_y()
            .radius(radius)
            .fill(theme.overlay_well)
            .hover(theme.hover)
            .press(theme.press)
            .role("button")
            .label(format!(
                "Searching {}. Click to search everything.",
                name.to_lowercase()
            ))
            .help("Search everything (Tab)")
            .focusable(true)
            .on_press_tx(|state: &mut AppState, tx| {
                state.omnibox.set_scope(Scope::All);
                tx.animated();
                tx.focus("omnibox-input", false);
            })
            .transition(scope_transition(reduced))
            .child(icon(glyph, theme::OMNIBOX_SEARCH_ICON).color(theme.icon))
            .child(
                text(name)
                    .font(type_::LABEL)
                    .color(theme.text)
                    .single_line(),
            ),
    )
}

fn scope_transition(reduced: bool) -> Transition {
    if reduced {
        Transition::none()
    } else {
        Transition::scale(theme::OMNIBOX_SCOPE_SCALE)
    }
}

pub(super) fn editor(state: &AppState, suggestions: &[Suggestion], theme: &Theme) -> El {
    let style = if state.toolbar_address_bar() {
        type_::BODY
    } else {
        theme::OMNIBOX_INPUT_TEXT
    };
    let placeholder = match state.omnibox.scope {
        Scope::All => "Search or type a URL",
        Scope::Bookmarks => "Search bookmarks",
        Scope::Commands => "Run a command",
    };
    let mut field = text_input(&state.omnibox.input, style);
    if !suggestions.is_empty() && state.omnibox.armed() {
        field = field.active_descendant(format!("omnibox-result-{}", state.omnibox.selected));
    }
    field
        .key("omnibox-input")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .selection_style(SelectionStyle::new(theme.selection).ink(theme.text))
        .placeholder(placeholder, theme.text_muted)
        .label(placeholder)
        .autofocus()
        .on_edit(|state: &mut AppState| &mut state.omnibox.input)
        .on_input_change(|state: &mut AppState, tx| {
            tx.instant();
            state.omnibox.selected = 0;
            state.omnibox.selection_moved = false;
            state.omnibox_edited();
            state.request_history_search();
        })
        .on_input_key(app::omnibox_input_key)
        .on_submit(app::submit_omnibox)
}
