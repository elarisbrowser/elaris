// SPDX-License-Identifier: GPL-3.0-only

//! A split's item in the sidebar's pinned and regular lists: its panes joined in one row, or a
//! chip when Split tabs is Compact.

use elaris_core::settings::SplitTabs;
use elaris_ui::{El, row};

use crate::app::AppState;
use crate::tab::{TabId, TabSection};
use crate::ui::components::hover_highlight;
use crate::ui::split_tabs::{self, SplitItem};
use crate::ui::theme::{self, Theme};

use super::row::tab_row;

#[derive(Clone, Copy)]
pub(super) enum TabRowStyle {
    Standalone,
    /// A pane in a split's row: whether the split is on screen, the pane leads it, and the pane
    /// shows only its icon.
    Grouped {
        shown: bool,
        focused: bool,
        folded: bool,
    },
}

pub(super) fn view(
    state: &AppState,
    section: TabSection,
    item: &SplitItem,
    index: usize,
    count: usize,
    theme: &Theme,
) -> El {
    let panes = item.panes.clone();
    let record = move |state: &mut AppState, rect, tx: &mut elaris_ui::Tx| {
        if state.tab_drag.record_group_rect(section, &panes, rect) {
            tx.animated();
            tx.motion(theme::TAB_REORDER_MOTION);
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            tx.live_only();
        }
    };
    if state.settings.split_tabs == SplitTabs::Compact {
        let panes = item.panes.clone();
        return split_tabs::chip(state, item, theme::ROW_HEIGHT, theme::ROW_RADIUS, theme)
            .w_full()
            .position_in_set(index + 1, count)
            .on_layout_tx(move |state: &mut AppState, rect, tx| {
                // Each pane stands where the chip does, so drops land before or after all of it.
                for id in &panes {
                    state.tab_drag.record_tab_rect(section, *id, rect);
                }
                record(state, rect, tx);
            });
    }
    let n = item.panes.len();
    let width = state.sidebar.width
        - crate::ui::sidebar::leading_padding(state)
        - crate::ui::sidebar::trailing_padding(state)
        - 2.0 * theme::SPLIT_INSET
        - (n - 1) as f32 * theme::SPLIT_PANE_GAP;
    let fold = split_tabs::fold(
        state.settings.split_tabs,
        item.shown,
        item.hovered(state),
        width,
        n,
    );
    let reorder = split_tabs::motion(state, theme::TAB_REORDER_MOTION);
    let active = state.browser.active_tab().map(|tab| tab.id());
    let mut group = row()
        .key(item.key())
        .w_full()
        .h(theme::ROW_HEIGHT)
        .gap(theme::SPLIT_PANE_GAP)
        .px(theme::SPLIT_INSET)
        .center_y()
        .radius(theme::ROW_RADIUS)
        .continuous_corners()
        .fill(if item.shown {
            theme.tab_active
        } else {
            theme.address_field
        })
        .on_layout_tx(record);
    if item.shown {
        group = group.shadow(
            theme::ACTIVE_SHADOW_Y,
            theme::ACTIVE_SHADOW_BLUR,
            theme.tab_active_shadow,
        );
    }
    if item.panes.iter().all(|id| state.tab_drag.is_hidden(*id)) {
        group = group.opacity(0.0).opacity_motion(elaris_ui::Anim::INSTANT);
    }
    let lit = |id: TabId| {
        id == item.focus || hover_highlight::hovered(state, &format!("tab-{}", id.raw()))
    };
    let mut previous = None;
    for (offset, id) in item.panes.iter().copied().enumerate() {
        let Some(tab) = state.browser.tab(id) else {
            continue;
        };
        let folded = fold.folds(id, item.focus);
        let mut pane = tab_row(
            state,
            tab,
            section,
            Some(id) == active,
            index + offset,
            count,
            theme,
            TabRowStyle::Grouped {
                shown: item.shown,
                focused: id == item.focus,
                folded,
            },
        )
        .h(theme::ROW_HEIGHT - 2.0 * theme::SPLIT_INSET)
        .radius(theme::ROW_RADIUS - theme::SPLIT_INSET)
        .min_w(0.0)
        .motion(reorder)
        .animate_layout();
        pane = if folded {
            pane.w(theme::SPLIT_FOLDED_PANE)
                .min_w(theme::SPLIT_FOLDED_PANE)
                .grow(0.0)
        } else {
            pane.w(0.0).grow(1.0)
        };
        if let Some(previous) = previous {
            pane = pane.child(split_tabs::separator(
                state,
                !lit(previous) && !lit(id),
                theme::ROW_PADDING,
                theme,
            ));
        }
        previous = Some(id);
        group = group.child(pane);
    }
    split_tabs::track_hover(group, item.panes[0])
}

/// Whether the optional marker should appear on a tab of the split on screen that sits apart
/// from its other panes, so no joined item shows the split.
pub(super) fn marked(state: &AppState, id: TabId) -> bool {
    state.settings.split_tab_markers && split_tabs::scattered(state, id)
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
