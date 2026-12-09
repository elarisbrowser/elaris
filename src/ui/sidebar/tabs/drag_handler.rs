// SPDX-License-Identifier: GPL-3.0-only

//! Pointer handling for dragging a tab: pressing, moving, and releasing it into a new place.

use elaris_ui::El;

use crate::app::AppState;
use crate::platform::haptics::{self, Haptic};
use crate::tab::TabId;
use crate::ui::TabDragMoveResult;
use crate::ui::sidebar::hover;
use crate::ui::theme;

pub(in crate::ui) fn tab_drag_handler(
    row: El,
    id: TabId,
    members: impl Fn(&AppState) -> Vec<TabId> + 'static,
) -> El {
    row.on_drag(move |state: &mut AppState, drag, tx| match drag.phase {
        elaris_ui::Phase::Down => {
            let members = members(state);
            hover::dismiss(state);
            let favourite_splits = crate::ui::split_tabs::favourite_splits(state);
            state.tab_drag.set_favourite_splits(favourite_splits);
            // A split drags as one card the size of its item, held where the pointer pressed it.
            let group = (members.len() > 1)
                .then(|| {
                    let item = state.tab_drag.group_rect(members[0])?;
                    let own = state.tab_drag.tab_rect(id)?;
                    Some((item, own))
                })
                .flatten();
            let (grab, size) = match group {
                Some((item, own)) => (
                    [
                        drag.start_x + own[0] - item[0],
                        drag.start_y + own[1] - item[1],
                    ],
                    [item[2], item[3]],
                ),
                None => ([drag.start_x, drag.start_y], [drag.w, drag.h]),
            };
            state.tab_drag.press_members(
                id,
                members,
                state.browser.tabs(),
                drag.window_point(),
                grab,
                size,
            );
        }
        elaris_ui::Phase::Move => {
            let result = state
                .tab_drag
                .move_to(state.browser.tabs(), drag.window_point());
            let active = state.tab_drag.is_dragging();
            // The card, not this row, says whether a split moves: a split that loses a tab
            // mid-drag rebuilds the held row as a lone tab.
            let grouped = state.tab_drag.card_members().len() > 1;
            let external =
                active && crate::app::cross_window_drag::track(state, id, grouped, drag, false);
            let outside_changed = state.tab_drag.set_outside(external);
            if !active {
                crate::app::cross_window_drag::clear(state.window_id);
            }
            let preview = (active && !external)
                .then(|| crate::ui::viewport::drop_preview(state, id, grouped, drag.window_point()))
                .flatten();
            if state.split_preview != preview {
                state.split_preview = preview;
                tx.motion(theme::TAB_REORDER_MOTION);
            }
            if state.tab_drag.is_dragging() || result == TabDragMoveResult::Cancelled {
                tx.animated();
            }
            if outside_changed
                || matches!(
                    result,
                    TabDragMoveResult::PreviewChanged | TabDragMoveResult::Cancelled
                )
            {
                tx.motion(theme::TAB_REORDER_MOTION);
            }
        }
        elaris_ui::Phase::Up => {
            #[cfg(elaris_ui = "macos")]
            crate::platform::macos::drag_overlay::hide(state.window_id);

            if !state.tab_drag.is_dragging()
                && crate::app::cross_window_drag::release_pending(state.window_id)
            {
                return;
            }

            let grouped = state.tab_drag.card_members().len() > 1;
            // A card that no longer matches its tabs, such as a split that broke up or was
            // reordered under it, drops nothing.
            let stale = state.tab_drag.is_dragging()
                && !state.browser.carries(id, state.tab_drag.card_members());
            let cancelled = drag.cancelled() || stale;
            let active = !cancelled && state.tab_drag.is_dragging();
            if active && !grouped {
                state
                    .tab_drag
                    .move_to(state.browser.tabs(), drag.window_point());
            }
            let external =
                active && crate::app::cross_window_drag::track(state, id, grouped, drag, true);
            if !external {
                crate::app::cross_window_drag::clear(state.window_id);
            }
            let detached = !external && active && crate::app::detach::release(state, id, grouped);
            state.tab_drag.set_outside(external);
            let target = (active && !external && !detached)
                .then(|| crate::ui::viewport::drop_preview(state, id, grouped, drag.window_point()))
                .flatten();
            state.split_preview = None;
            let (was_dragging, drop) = state.tab_drag.end(
                state.browser.tabs(),
                cancelled || external || detached || target.is_some(),
            );
            if let Some(target) = target {
                if state.horizontal_tabs() {
                    // The page owns the drop. Reveal the strip tab immediately instead of
                    // animating the floating card back over the newly opened pane.
                    state.tab_drag.cancel();
                }
                match target {
                    crate::ui::viewport::DropPreview::Side(side) => {
                        state.place_split_tab(id, side);
                    }
                    // A whole split dropped on the page comes on screen as it is. Parking
                    // first closes an open picker, which would otherwise take just this tab.
                    crate::ui::viewport::DropPreview::Page => {
                        state.browser.park_split();
                        state.browser.activate_tab(id);
                        state.refresh_active_page();
                    }
                }
                haptics::play(Haptic::Snap);
                tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
            }
            if let Some(drop) = drop {
                match state.commit_tab_move_group(
                    &drop.tabs,
                    drop.target.section,
                    drop.target.index,
                ) {
                    Ok(()) => haptics::play(Haptic::Tap),
                    Err(error) => {
                        eprintln!("Elaris: {error}");
                        state.tab_drag.cancel();
                    }
                }
            }
            if was_dragging {
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
                tx.wake_after(std::time::Duration::ZERO);
            }
        }
    })
}
