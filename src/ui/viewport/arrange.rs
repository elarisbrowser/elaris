// SPDX-License-Identifier: GPL-3.0-only

//! Rearranging a split by hand: a Move grip near the top of each pane drags it onto another
//! pane, to swap the two or to put it beside, above or below that pane.

use elaris_ui::tok::type_;
use elaris_ui::{Anim, Cursor, El, Phase, Spring, el, icon, row, text};

use crate::app::AppState;
use crate::browser::split::{PaneDrop, Split};
use crate::tab::TabId;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

/// How far down a pane the pointer shows its grip.
pub(super) const GRIP_BAND: f32 = 40.0;
const GRIP_TOP: f32 = 6.0;
const GRIP_HEIGHT: f32 = 18.0;
const GRIP_ICON: f32 = 12.0;
const CARD_WIDTH: f32 = 220.0;
/// How much of the dragged pane still shows through while it is away.
const SOURCE_DIM: f32 = 0.72;

/// A pane being dragged by its grip, the tab it showed when the drag began, and where it would
/// land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneDrag {
    pub(crate) from: usize,
    pub(crate) tab: TabId,
    pub(crate) target: Option<(usize, PaneDrop)>,
    /// The tab the target pane showed when it was picked. The drop lands only while that pane
    /// still shows it, as a closing pane shifts the others into its slot.
    pub(crate) onto: Option<TabId>,
}

/// The split on screen when its panes can be rearranged: two or more, each showing a tab.
fn arrangeable(state: &AppState) -> Option<Split> {
    state
        .browser
        .displayed_split()
        .filter(|split| split.pane_count >= 2 && split.panes().iter().all(Option::is_some))
        .filter(|_| state.browser.fullscreen_tab().is_none())
}

/// Shows pane `side`'s grip while the pointer is within [`GRIP_BAND`] of its top. True when
/// that changed, so the view needs rebuilding.
pub(super) fn track_grip(state: &mut AppState, side: usize, y: Option<f32>) -> bool {
    let grip = y
        .filter(|y| *y < GRIP_BAND && arrangeable(state).is_some())
        .map(|_| side);
    let changed = state.pane_grip != grip && (grip.is_some() || state.pane_grip == Some(side));
    if changed {
        state.pane_grip = grip;
    }
    changed
}

/// The Move grip drawn over pane `side`, faded out until the pointer nears it.
pub(super) fn grip(state: &AppState, theme: &Theme, side: usize, reduced: bool) -> Option<El> {
    let split = arrangeable(state)?;
    let tab = split.panes()[side].and_then(|id| state.browser.tab(id))?;
    let id = tab.id();
    // A drag's grip stays on the pane it left only while that pane still shows the dragged tab.
    let shown = state
        .pane_drag
        .map_or(state.pane_grip == Some(side), |drag| {
            drag.from == side && drag.tab == id
        });
    let fade = match (reduced, shown) {
        (true, _) => Anim::INSTANT,
        (false, true) => theme::HOVER_ENTER,
        (false, false) => theme::HOVER_EXIT,
    };
    let grip = row()
        .key("pane-grip")
        .h(GRIP_HEIGHT)
        .px(8.0)
        .gap(4.0)
        .center()
        .radius(GRIP_HEIGHT / 2.0)
        .fill(theme.overlay_panel)
        .border(1.0, theme.overlay_border)
        .shadow(4.0, 16.0, theme.overlay_shadow)
        .opacity(if shown { 1.0 } else { 0.0 })
        .opacity_motion(fade)
        .cursor(if state.pane_drag.is_some() {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
        .label(format!("Move {}", tab.label()))
        .child(icon(&icons::GRIP, GRIP_ICON).color(theme.text_muted))
        .child(text("Move").font(type_::LABEL).color(theme.text_muted))
        .on_drag(move |state: &mut AppState, drag, tx| {
            let point = drag.window_point();
            match drag.phase {
                Phase::Down => {
                    state.pane_drag = Some(PaneDrag {
                        from: side,
                        tab: id,
                        target: None,
                        onto: None,
                    });
                    state.pane_drag_card.set(card_origin(point));
                    tx.animated();
                }
                Phase::Move => {
                    state.pane_drag_card.set(card_origin(point));
                    let target = drop_target(state, side, point);
                    let onto = target.and_then(|(to, _)| shown_in(state, to));
                    match &mut state.pane_drag {
                        Some(drag) if (drag.target, drag.onto) != (target, onto) => {
                            drag.target = target;
                            drag.onto = onto;
                            tx.animated();
                        }
                        _ => tx.live_only(),
                    }
                }
                Phase::Up => {
                    // The split or its layout may have changed since the last move, so the
                    // drop lands only if it is still the one the preview showed.
                    if let Some(PaneDrag {
                        tab,
                        target: Some((to, drop)),
                        onto,
                        ..
                    }) = state.pane_drag.take()
                        && !drag.cancelled()
                        && arrangeable(state)
                            .is_some_and(|split| split.panes().get(side) == Some(&Some(tab)))
                        && drop_target(state, side, point) == Some((to, drop))
                        && shown_in(state, to) == onto
                        && state.browser.move_pane(side, to, drop)
                    {
                        // Keys follow the active page to its new side.
                        tx.focus(super::panes::page_focus_key(&state.browser), false);
                    }
                    state.pane_grip = None;
                    tx.animated();
                }
            }
        });
    let grip = if shown { grip } else { grip.inert() };
    // A full-width track centres the grip over the pane.
    Some(
        row()
            .key("pane-grip-track")
            .pin(Some(0.0), Some(GRIP_TOP), Some(0.0), None)
            .justify_center()
            .child(grip),
    )
}

/// The top-left of the dragged pane's card, centred on the pointer.
fn card_origin([x, y]: [f32; 2]) -> [f32; 2] {
    [x - CARD_WIDTH / 2.0, y - theme::ROW_HEIGHT / 2.0]
}

/// The tab pane `index` of the split on screen shows.
fn shown_in(state: &AppState, index: usize) -> Option<TabId> {
    state
        .browser
        .displayed_split()?
        .panes()
        .get(index)
        .copied()?
}

/// The pane under `point` and how pane `from` would land on it, when that changes the split.
fn drop_target(state: &AppState, from: usize, point: [f32; 2]) -> Option<(usize, PaneDrop)> {
    let split = state.browser.displayed_split()?;
    let to = split.pane_at(state.split_rect, point)?;
    let [x, y, width, height] = split.pane_rect(state.split_rect, to);
    let drop = PaneDrop::at([(point[0] - x) / width, (point[1] - y) / height]);
    split.moved(from, to, drop).map(|_| (to, drop))
}

/// While a pane is dragged: its own pane dimmed, and the place it would land lit in the
/// layout it would make, springing there from the pane as the target changes.
pub(super) fn preview(
    state: &AppState,
    split: &Split,
    theme: &Theme,
    radius: f32,
    reduced: bool,
) -> Vec<El> {
    // A pane closing mid-drag can slide another tab into the dragged slot.
    let Some(drag) = state
        .pane_drag
        .filter(|drag| split.panes().get(drag.from) == Some(&Some(drag.tab)))
    else {
        return Vec::new();
    };
    let [_, _, width, height] = state.split_rect;
    let rect = [0.0, 0.0, width, height];
    let [x, y, w, h] = split.pane_rect(rect, drag.from);
    let source = el()
        .key("pane-drag-source")
        .absolute(x, y)
        .size(w, h)
        .radius(radius)
        .fill(theme.page.alpha(SOURCE_DIM))
        .inert()
        .a11y_hidden();
    let landing = drag.target.and_then(|(to, drop)| {
        if split.panes().get(to).copied().flatten() != drag.onto {
            return None;
        }
        let moved = split.moved(drag.from, to, drop)?;
        let id = split.panes()[drag.from];
        let index = moved.panes().iter().position(|pane| *pane == id)?;
        Some((moved.pane_rect(rect, index), drop))
    });
    let ([x, y, w, h], label) = landing.map_or(([x, y, w, h], ""), |(rect, drop)| {
        (
            rect,
            if drop == PaneDrop::Swap {
                "Swap"
            } else {
                "Move here"
            },
        )
    });
    let target = super::overlay::indicator(theme, radius)
        .key("pane-drop-preview")
        .absolute(x, y)
        .size(w, h)
        .border(2.0, theme.accent)
        .center()
        .opacity(if landing.is_some() { 1.0 } else { 0.0 })
        .motion(if reduced {
            Spring::NONE
        } else {
            theme::TAB_REORDER_MOTION
        })
        .child(
            text(label)
                .font(type_::LABEL)
                .color(theme.text)
                .fill(theme.overlay_panel)
                .radius(GRIP_HEIGHT / 2.0)
                .px(10.0)
                .py(3.0),
        );
    vec![source, target]
}

/// The card that follows the pointer while a pane is dragged, showing the pane's tab.
pub(super) fn card(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) {
    let Some(tab) = state
        .pane_drag
        .filter(|drag| state.browser.visible_tabs().get(drag.from) == Some(&Some(drag.tab)))
        .and_then(|drag| state.browser.tab(drag.tab))
    else {
        return;
    };
    let card = row()
        .key("pane-drag-card")
        .absolute(0.0, 0.0)
        .live_offset(&state.pane_drag_card)
        .size(CARD_WIDTH, theme::ROW_HEIGHT)
        .px(theme::ROW_PADDING)
        .gap(theme::ROW_GAP)
        .center_y()
        .radius(theme::ROW_RADIUS)
        .continuous_corners()
        .clip_soft(0.0)
        .fill(theme.tab_drag)
        .shadow(
            theme::TAB_DRAG_SHADOW_Y,
            theme::TAB_DRAG_SHADOW_BLUR,
            theme.tab_active_shadow,
        )
        .child(crate::ui::sidebar::tabs::tab_icon(
            state,
            tab,
            true,
            theme::ICON,
            theme,
        ))
        .child(
            text(tab.label())
                .font(type_::BODY)
                .color(theme.text)
                .single_line()
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    overlays.push(
        el().key("pane-drag-layer")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .inert()
            .a11y_hidden()
            .child(card),
    );
}
