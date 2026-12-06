// SPDX-License-Identifier: GPL-3.0-only

//! Presentation and membership for the two tabs in a split group.

use elaris_ui::{El, row};

use crate::app::AppState;
use crate::tab::{TabId, TabSection};
use crate::ui::theme::{self, Theme};

use super::row::tab_row;

#[derive(Clone, Copy)]
pub(super) enum TabRowStyle {
    Standalone,
    Grouped { selected: bool },
}

/// The joined pair holding `id` in `section`: the first two tabs of a split the window keeps,
/// shown or put away, when both sit in that section.
pub(super) fn members(state: &AppState, section: TabSection, id: TabId) -> Option<[TabId; 2]> {
    state.browser.splits().find_map(|split| {
        let [Some(left), Some(right), ..] = split.panes else {
            return None;
        };
        let members = [left, right];
        (members.contains(&id)
            && members.iter().all(|id| {
                state
                    .browser
                    .tab(*id)
                    .is_some_and(|tab| tab.section() == section)
            }))
        .then_some(members)
    })
}

/// Keys a split pair's row by its first tab, so each pair keeps its own place in the tree.
pub(super) fn group_key(first: TabId) -> String {
    format!("split-tab-group-{}", first.raw())
}

pub(super) fn view(
    state: &AppState,
    section: TabSection,
    members: [TabId; 2],
    index: usize,
    count: usize,
    theme: &Theme,
) -> El {
    let active = state.browser.active_tab().map(|tab| tab.id());
    let selected = active.is_some_and(|active| members.contains(&active));
    let mut group = row()
        .key(group_key(members[0]))
        .w_full()
        .h(theme::ROW_HEIGHT)
        .gap(2.0)
        .px(3.0)
        .center_y()
        .radius(theme::ROW_RADIUS)
        .continuous_corners()
        .fill(if selected {
            theme.tab_active
        } else {
            theme.address_field
        })
        .on_layout_tx(move |state: &mut AppState, rect, tx| {
            if state.tab_drag.record_group_rect(section, members, rect) {
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
                tx.wake_after(std::time::Duration::ZERO);
            } else {
                tx.live_only();
            }
        });
    if selected {
        group = group.shadow(
            theme::ACTIVE_SHADOW_Y,
            theme::ACTIVE_SHADOW_BLUR,
            theme.tab_active_shadow,
        );
    }
    if members.iter().all(|id| state.tab_drag.is_hidden(*id)) {
        group = group.opacity(0.0).opacity_motion(elaris_ui::Anim::INSTANT);
    }
    for (offset, id) in members.into_iter().enumerate() {
        if let Some(tab) = state.browser.tab(id) {
            group = group.child(
                tab_row(
                    state,
                    tab,
                    section,
                    Some(id) == active,
                    index + offset,
                    count,
                    theme,
                    TabRowStyle::Grouped { selected },
                )
                .w(0.0)
                .grow(1.0)
                .h(theme::ROW_HEIGHT - 6.0)
                .radius(theme::ROW_RADIUS - 3.0),
            );
        }
    }
    group
}

/// Whether the optional marker should appear on a tab outside the joined split row.
pub(super) fn marked(state: &AppState, id: TabId) -> bool {
    if !state.settings.split_tab_markers {
        return false;
    }
    let in_split = state.browser.displayed_split().is_some_and(|split| {
        let panes = split.panes(state.browser.split_view_limit);
        panes.iter().all(Option::is_some) && panes.contains(&Some(id))
    });
    in_split && members(state, TabSection::Regular, id).is_none()
}

/// A short bar along a favourite tile's foot, or down a tab row's leading edge, that marks a tab
/// shown in the split.
pub(super) fn marker(id: TabId, active: bool, tile: bool, theme: &Theme) -> El {
    let bar = theme::HORIZONTAL_SPLIT_MARKER_HEIGHT;
    let mark = elaris_ui::el()
        .key(format!("split-tab-marker-{}", id.raw()))
        .radius(bar / 2.0)
        .fill(if active {
            theme.accent
        } else {
            theme.text_muted
        });
    let lane = if tile {
        row()
            .pin(Some(0.0), None, Some(0.0), Some(bar))
            .justify_center()
            .child(mark.size(theme::ICON, bar))
    } else {
        elaris_ui::col()
            .pin(Some(bar), Some(0.0), None, Some(0.0))
            .center_y()
            .child(mark.size(bar, theme::ICON))
    };
    lane.inert().a11y_hidden()
}
