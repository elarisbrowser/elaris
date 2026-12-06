// SPDX-License-Identifier: GPL-3.0-only

//! Tab rows and favourite tiles: the rendered element for one tab in either section.

use elaris_core::settings::PinnedClose;
use elaris_ui::{El, Spring, el};

use super::drag_handler::tab_drag_handler;
use super::icon::{dim_if_asleep, tab_icon, with_audio};
use super::split::{self, TabRowStyle, members as split_group_members};
use crate::app::AppState;
use crate::tab::{Tab, TabId, TabSection};
use crate::ui::components::controls::{icon_button_style, row_button_titled, row_title};
use crate::ui::icons;
use crate::ui::sidebar::hover;
use crate::ui::theme::{self, Theme};

/// Shows the pressed tab, or toggles it in the selection under Ctrl (Cmd on macOS). The
/// commit is instant, as a shortcut's is: a press animates by default, and the new page's
/// pane would wait for its entrance before the page appears.
pub(in crate::ui) fn activate_pressed(state: &mut AppState, id: TabId, tx: &mut elaris_ui::Tx) {
    tx.instant();
    tx.color_motion(theme::SELECTION_MOTION);
    state.press_tab(id, tx);
}

/// Closes the tab. The commit is instant, as a pressed tab's is: the neighbour that takes over
/// would otherwise wait for its pane's entrance, and its page would show black meanwhile.
pub(in crate::ui) fn close_pressed(state: &mut AppState, id: TabId, tx: &mut elaris_ui::Tx) {
    tx.instant();
    state.close(id);
}

/// The button at the end of a tab in `section`. A pinned tab away from its pinned page shows a
/// back arrow, active or not, so the list tells which pinned tabs have wandered off. Otherwise
/// it is a close button, which a pinned tab shows only when closing it really closes it.
pub(in crate::ui) fn end_button(
    state: &AppState,
    tab: &Tab,
    section: TabSection,
    active: bool,
    theme: &Theme,
) -> Option<El> {
    if section == TabSection::Pinned && tab.left_pinned_page() {
        return Some(pinned_back(tab, theme));
    }
    if section != TabSection::Regular && state.settings.pinned_close != PinnedClose::Close {
        return None;
    }
    let id = tab.id();
    let close = icon_button_style(
        &format!("close-{}", id.raw()),
        "Close tab",
        &icons::CLOSE,
        theme::CLOSE_BUTTON,
        theme,
    )
    .hover(theme.hover)
    .on_press_tx(move |state: &mut AppState, tx| close_pressed(state, id, tx));
    Some(if active {
        close
    } else {
        close.group_opacity(0.0, 1.0)
    })
}

/// Takes a pinned tab back to its pinned page, named in the button's tooltip.
fn pinned_back(tab: &Tab, theme: &Theme) -> El {
    let id = tab.id();
    let label = match tab.pinned_page() {
        Some(page) if !page.title.is_empty() => format!("Back to {}", page.title),
        _ => "Back to pinned page".to_owned(),
    };
    icon_button_style(
        &format!("pinned-back-{}", id.raw()),
        &label,
        &icons::BACK,
        theme::CLOSE_BUTTON,
        theme,
    )
    .hover(theme.hover)
    .on_press(move |state: &mut AppState| {
        state.reset_pinned(id);
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn favourite_tile(
    state: &AppState,
    tab: &Tab,
    active: bool,
    index: usize,
    count: usize,
    width: f32,
    motion: Spring,
    theme: &Theme,
) -> El {
    let id = tab.id();
    let label = tab.label();
    let hidden = state.tab_drag.is_hidden(id);
    let mut tile = el()
        .key(format!("favourite-{}", id.raw()))
        .w(width)
        .h(theme::FAVOURITE_TILE_HEIGHT)
        .center()
        .radius(theme::FAVOURITE_TILE_RADIUS)
        .continuous_corners()
        .motion(motion)
        .press_scale(theme::PRESS_SCALE)
        .label(label)
        .child(
            tab_icon(state, tab, active, theme::FAVOURITE_ICON, theme)
                .key(format!("favourite-icon-{}", id.raw())),
        )
        .position_in_set(index + 1, count)
        .on_press_tx(move |state: &mut AppState, tx| activate_pressed(state, id, tx))
        .on_middle_press(move |state: &mut AppState, tx| close_pressed(state, id, tx))
        .on_secondary_press(move |state: &mut AppState, press, _| {
            state.open_context_menu(Some(id), press);
        })
        .on_layout_tx(move |state: &mut AppState, rect, tx| {
            let target_ready = state
                .tab_drag
                .record_tab_rect(TabSection::Favourite, id, rect);
            if target_ready {
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
                tx.wake_after(std::time::Duration::ZERO);
            } else {
                tx.live_only();
            }
        });
    tile = tab_drag_handler(tile, id, vec![id]);
    if active {
        tile = tile.fill(theme.tab_active);
    } else if state.tab_selected(id) {
        tile = tile.fill(theme.tab_drag);
    } else {
        tile = tile.fill(theme.address_field);
    }
    if split::marked(state, id) {
        tile = tile.child(split::marker(id, active, true, theme));
    }
    if tab.asleep {
        tile = tile.description_static("Hibernated");
    }
    tile = dim_if_asleep(tile, tab);
    if hidden {
        tile = tile.opacity(0.0).opacity_motion(elaris_ui::Anim::INSTANT);
    }
    hover::attach(tile, id)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tab_row(
    state: &AppState,
    tab: &Tab,
    section: TabSection,
    active: bool,
    index: usize,
    count: usize,
    theme: &Theme,
    style: TabRowStyle,
) -> El {
    let id = tab.id();
    let label = tab.label();
    let hidden = state.tab_drag.is_hidden(id);
    let color = if active { theme.text } else { theme.text_muted };
    let leading = with_audio(
        tab_icon(state, tab, active, theme::ICON, theme),
        tab,
        active,
        theme,
    );
    let title = row_title(label, color);
    let mut row = row_button_titled(&format!("tab-{}", id.raw()), leading, label, title, theme)
        .hover_group()
        .children(end_button(state, tab, section, active, theme))
        .position_in_set(index + 1, count);
    row = row
        .on_press_tx(move |state: &mut AppState, tx| activate_pressed(state, id, tx))
        .on_middle_press(move |state: &mut AppState, tx| close_pressed(state, id, tx))
        .on_secondary_press(move |state: &mut AppState, press, _| {
            state.open_context_menu(Some(id), press);
        });
    match style {
        TabRowStyle::Standalone if active => row = row.fill(theme.tab_active),
        TabRowStyle::Standalone if state.tab_drag.is_hidden(id) || state.tab_selected(id) => {
            row = row.fill(theme.tab_drag);
        }
        TabRowStyle::Grouped { selected } => {
            row = row.fill(if selected {
                theme.address_field
            } else {
                theme.tab_drag
            });
        }
        TabRowStyle::Standalone => {}
    }
    if active && matches!(style, TabRowStyle::Standalone) {
        row = row.shadow(
            theme::ACTIVE_SHADOW_Y,
            theme::ACTIVE_SHADOW_BLUR,
            theme.tab_active_shadow,
        );
    }
    if matches!(style, TabRowStyle::Standalone) && split::marked(state, id) {
        row = row.child(split::marker(id, active, false, theme));
    }
    row = dim_if_asleep(row, tab);
    if hidden {
        row = row.opacity(0.0).opacity_motion(elaris_ui::Anim::INSTANT);
    }
    let drag_members = split_group_members(state, section)
        .filter(|pair| pair.contains(&id))
        .map_or_else(|| vec![id], |pair| pair.to_vec());
    row = tab_drag_handler(row, id, drag_members);
    let row = row.on_layout_tx(move |state: &mut AppState, rect, tx| {
        let target_ready = state.tab_drag.record_tab_rect(section, id, rect);
        if target_ready {
            tx.animated();
            tx.motion(theme::TAB_REORDER_MOTION);
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            tx.live_only();
        }
    });
    hover::attach(row, id)
}
