// SPDX-License-Identifier: GPL-3.0-only

//! One item per split in every tab bar: which tabs it holds, which one leads it, how far it folds,
//! and the parts the sidebar and the strip share: the chip and the badges on a pane's icon.

use elaris_core::settings::SplitTabs;
use elaris_ui::tok::type_;
use elaris_ui::{Anim, El, Spring, Tx, el, icon, row, text};

use crate::app::AppState;
use crate::tab::{Tab, TabId, TabSection};
use crate::ui::components::controls::icon_button_style;
use crate::ui::icons;
use crate::ui::sidebar::drag::PreviewItem;
use crate::ui::sidebar::tabs::{activate_pressed, close_pressed, tab_drag_handler, tab_icon};
use crate::ui::theme::{self, Theme};

/// A split shown as one item: its tabs in pane order, the one that leads it, and whether it is
/// on screen.
pub(crate) struct SplitItem {
    pub(crate) panes: Vec<TabId>,
    pub(crate) focus: TabId,
    pub(crate) shown: bool,
}

impl SplitItem {
    /// The split holding `id`, when every one of its tabs sits in `section`. The focused pane is
    /// the active tab while the split is on screen, else the one used last.
    pub(crate) fn find(state: &AppState, section: TabSection, id: TabId) -> Option<Self> {
        let panes = members(state, section, id)?;
        let active = state
            .browser
            .active_tab()
            .map(Tab::id)
            .filter(|active| panes.contains(active));
        let focus = active
            .or_else(|| {
                state
                    .browser
                    .recent_tabs()
                    .into_iter()
                    .find(|tab| panes.contains(tab))
            })
            .unwrap_or(panes[0]);
        Some(Self {
            shown: active.is_some(),
            focus,
            panes,
        })
    }

    pub(crate) fn key(&self) -> String {
        group_key(self.panes[0])
    }

    /// Whether the pointer is over the item.
    pub(crate) fn hovered(&self, state: &AppState) -> bool {
        state.sidebar.split_hover == Some(self.panes[0])
    }
}

/// One entry in a tab list: a tab or a drop slot, or a split shown whole.
pub(crate) enum Unit {
    Item(PreviewItem),
    Split(SplitItem),
}

/// Joins each split whose tabs all show in `section` into one unit, where its first tab is.
pub(crate) fn units(state: &AppState, section: TabSection, items: &[PreviewItem]) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut joined = Vec::new();
    for item in items.iter().copied() {
        let split = match item {
            PreviewItem::Tab(id) => SplitItem::find(state, section, id).filter(|split| {
                split
                    .panes
                    .iter()
                    .all(|id| items.contains(&PreviewItem::Tab(*id)))
            }),
            PreviewItem::SourceSlot(_) | PreviewItem::DropSlot(_, _) => None,
        };
        match split {
            Some(split) if joined.contains(&split.panes[0]) => {}
            Some(split) => {
                joined.push(split.panes[0]);
                units.push(Unit::Split(split));
            }
            None => units.push(Unit::Item(item)),
        }
    }
    units
}

/// The tabs of the split holding `id`, in pane order, when every one of them sits in `section`.
pub(crate) fn members(state: &AppState, section: TabSection, id: TabId) -> Option<Vec<TabId>> {
    let split = state.browser.splits().find(|split| split.contains(id))?;
    let panes: Vec<_> = split.tabs().collect();
    let in_section = panes.iter().all(|pane| {
        state
            .browser
            .tab(*pane)
            .is_some_and(|tab| tab.section() == section)
    });
    (panes.len() >= 2 && in_section).then_some(panes)
}

/// Every split whose tabs are all favourites, each in pane order: the grid shows each as one tile.
pub(crate) fn favourite_splits(state: &AppState) -> Vec<Vec<TabId>> {
    state
        .browser
        .splits()
        .filter_map(|split| members(state, TabSection::Favourite, split.tabs().next()?))
        .collect()
}

/// Whether `id` is a tab of the split on screen that no joined item shows, because its panes sit
/// in different sections.
pub(crate) fn scattered(state: &AppState, id: TabId) -> bool {
    let Some(tab) = state.browser.tab(id) else {
        return false;
    };
    state
        .browser
        .displayed_split()
        .is_some_and(|split| split.panes().iter().all(Option::is_some) && split.contains(id))
        && members(state, tab.section(), id).is_none()
}

/// Keys a split's item by its first tab, so each split keeps its own place in the tree.
pub(crate) fn group_key(first: TabId) -> String {
    format!("split-tab-group-{}", first.raw())
}

/// How much of a split's panes show their titles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fold {
    /// Every pane keeps its title.
    Open,
    /// Only the focused pane keeps its title; the others show their icon.
    Folded,
    /// Every pane shows only its icon.
    Resting,
}

impl Fold {
    /// Whether `pane` shows only its icon.
    pub(crate) fn folds(self, pane: TabId, focus: TabId) -> bool {
        match self {
            Self::Open => false,
            Self::Folded => pane != focus,
            Self::Resting => true,
        }
    }
}

/// How a split folds under `setting`. `width` is the room its item has, `awake` that the pointer
/// wakes it. Auto and Collapsed rest a split that is off screen until it wakes.
pub(crate) fn fold(setting: SplitTabs, shown: bool, awake: bool, width: f32, panes: usize) -> Fold {
    let folds = match setting {
        SplitTabs::Expanded | SplitTabs::Compact => return Fold::Open,
        SplitTabs::Collapsed => true,
        SplitTabs::Auto => width / (panes.max(1) as f32) < theme::SPLIT_FOLD_WIDTH,
    };
    if !shown && !awake {
        Fold::Resting
    } else if folds {
        Fold::Folded
    } else {
        Fold::Open
    }
}

/// `spring`, or no motion when the system asks for less of it.
pub(crate) fn motion(state: &AppState, spring: Spring) -> Spring {
    if state.sidebar.hover.reduced.get() {
        Spring::NONE
    } else {
        spring
    }
}

fn hover_anim(state: &AppState) -> Anim {
    if state.sidebar.hover.reduced.get() {
        Anim::INSTANT
    } else {
        theme::HOVER_EXIT
    }
}

/// Tracks the pointer over a split's item, by its first pane.
pub(crate) fn track_hover(item: El, first: TabId) -> El {
    item.on_hover_change(move |state: &mut AppState, inside, tx| {
        let hovered = inside.then_some(first);
        if state.sidebar.split_hover != hovered
            && (inside || state.sidebar.split_hover == Some(first))
        {
            state.sidebar.split_hover = hovered;
            tx.animated();
        }
    })
}

/// Tracks the pointer over one part of a split's item, keyed `key`.
fn track_part(part: El, key: String) -> El {
    part.on_hover_change(move |state: &mut AppState, inside, tx: &mut Tx| {
        let current = state.sidebar.split_hover_part.as_deref() == Some(key.as_str());
        if inside != current {
            state.sidebar.split_hover_part = inside.then(|| key.clone());
            tx.animated();
        }
    })
}

fn part_hovered(state: &AppState, key: &str) -> bool {
    state.sidebar.split_hover_part.as_deref() == Some(key)
}

/// The hairline before a pane, which hides beside the focused or hovered pane.
pub(crate) fn separator(state: &AppState, visible: bool, inset: f32, theme: &Theme) -> El {
    el().pin(Some(-1.5), Some(inset), None, Some(inset))
        .w(1.0)
        .fill(theme.separator)
        .opacity(if visible { 1.0 } else { 0.0 })
        .opacity_motion(hover_anim(state))
        .inert()
        .a11y_hidden()
}

/// The close badge a pane folded to its icon shows, where closing its tab is allowed. A pinned
/// tab away from its pinned page shows its back badge instead, on the icon.
pub(crate) fn folded_close(state: &AppState, tab: &Tab, theme: &Theme) -> Option<El> {
    let section = tab.section();
    let closable = section == TabSection::Regular
        || state.settings.pinned_close == elaris_core::settings::PinnedClose::Close;
    (closable && !(section == TabSection::Pinned && tab.left_pinned_page()))
        .then(|| close_badge(state, tab.id(), theme))
}

/// A small close button on a folded pane's top corner; it shows when the pane is hovered.
pub(crate) fn close_badge(state: &AppState, id: TabId, theme: &Theme) -> El {
    let key = format!("close-{}", id.raw());
    let hovered =
        crate::ui::components::hover_highlight::hovered(state, &format!("tab-{}", id.raw()))
            || crate::ui::components::hover_highlight::hovered(
                state,
                &crate::ui::horizontal_tabs::key(id),
            );
    let size = theme::SPLIT_CLOSE_BADGE;
    let reach = -5.0;
    el().key(key)
        .pin(None, Some(reach), Some(reach), None)
        .size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(theme.overlay_control)
        .border(theme::SPLIT_BADGE_RING, theme.window)
        .child(icon(&icons::CLOSE, 9.0).color(theme.text))
        .label("Close tab")
        .help("Close tab")
        .scale(if hovered { 1.0 } else { 0.6 })
        .scale_motion(motion(state, theme::TAB_REORDER_MOTION))
        .group_opacity(0.0, 1.0)
        .on_press_tx(move |state: &mut AppState, tx| close_pressed(state, id, tx))
}

/// The accent badge on a pinned pane's icon that takes the tab back to its pinned page.
pub(crate) fn back_badge(state: &AppState, id: TabId, size: f32, theme: &Theme) -> El {
    let key = format!("pinned-back-{}", id.raw());
    let grown = part_hovered(state, &key);
    let badge = el()
        .key(key.clone())
        .pin(None, None, Some(-4.0), Some(-4.0))
        .size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(theme.accent)
        .border(theme::SPLIT_BADGE_RING, theme.window)
        .child(icon(&icons::BACK, size * 0.6).color(theme.window))
        .label("Back to pinned page")
        .help("Back to pinned page")
        .scale(if grown { 1.2 } else { 1.0 })
        .scale_motion(motion(state, theme::TAB_REORDER_MOTION))
        .on_press(move |state: &mut AppState| state.reset_pinned(id));
    track_part(badge, key)
}

/// A tab's icon with what belongs on it when only the icon shows.
pub(crate) fn badged_icon(
    state: &AppState,
    tab: &Tab,
    active: bool,
    size: f32,
    theme: &Theme,
) -> El {
    let icon = tab_icon(state, tab, active, size, theme);
    if tab.section() == TabSection::Pinned && tab.left_pinned_page() {
        el().size(size, size).child(icon).child(back_badge(
            state,
            tab.id(),
            theme::SPLIT_BACK_BADGE,
            theme,
        ))
    } else {
        icon
    }
}

/// The chip a split shows as when Split tabs is Compact, and in the compact tabs bar: its
/// favicons stacked, the focused pane's title, the pane count and a close button. Hovering fans
/// the favicons apart so each is its own target.
pub(crate) fn chip(
    state: &AppState,
    item: &SplitItem,
    height: f32,
    radius: f32,
    theme: &Theme,
) -> El {
    let hovered = item.hovered(state);
    let reorder = motion(state, theme::TAB_REORDER_MOTION);
    let surface = if item.shown {
        theme.tab_active
    } else {
        theme.address_field
    };
    let mut stack = row().key("split-chip-stack").center_y().pl(2.0);
    for (index, id) in item.panes.iter().copied().enumerate() {
        let Some(tab) = state.browser.tab(id) else {
            continue;
        };
        let key = format!("split-chip-icon-{}", id.raw());
        let lifted = part_hovered(state, &key);
        let ring = if item.shown && id == item.focus {
            theme.accent
        } else {
            surface
        };
        let mut face = el()
            .key(key.clone())
            .size(theme::SPLIT_CHIP_ICON, theme::SPLIT_CHIP_ICON)
            .center()
            .radius(5.0)
            .fill(surface)
            .border(2.0, ring)
            .child(tab_icon(
                state,
                tab,
                id == item.focus,
                theme::SPLIT_CHIP_ICON - 4.0,
                theme,
            ))
            .label(tab.label())
            .offset(0.0, if lifted { -theme::SPLIT_CHIP_LIFT } else { 0.0 })
            .offset_motion(reorder)
            .motion(reorder)
            .animate_layout()
            .on_press_tx(move |state: &mut AppState, tx| activate_pressed(state, id, tx));
        if index > 0 {
            face = face.ml(if hovered {
                theme::SPLIT_CHIP_FAN
            } else {
                theme::SPLIT_CHIP_OVERLAP
            });
        }
        if tab.section() == TabSection::Pinned && tab.left_pinned_page() {
            face = face.child(back_badge(state, id, 11.0, theme));
        }
        stack = stack.child(track_part(face, key));
    }
    let focus = item.focus;
    let title = state.browser.tab(focus).map_or("", Tab::label);
    let close = icon_button_style(
        &format!("close-{}", focus.raw()),
        "Close tab",
        &icons::CLOSE,
        theme::CLOSE_BUTTON,
        theme,
    )
    .on_press_tx(move |state: &mut AppState, tx| close_pressed(state, focus, tx));
    let count = text(item.panes.len().to_string())
        .key("split-chip-count")
        .font(type_::LABEL)
        .color(theme.text_muted)
        .single_line()
        .opacity(if hovered || item.shown { 0.0 } else { 1.0 })
        .opacity_motion(hover_anim(state))
        .a11y_hidden();
    let mut chip = row()
        .key(item.key())
        .h(height)
        .pl(theme::ROW_PADDING)
        .pr(theme::ROW_PADDING / 2.0)
        .gap(theme::ROW_GAP)
        .center_y()
        .radius(radius)
        .continuous_corners()
        .fill(surface)
        .press_scale(theme::PRESS_SCALE)
        .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .label(title)
        .hover_group()
        .child(stack)
        .child(
            text(title)
                .key("split-chip-title")
                .font(type_::BODY)
                .color(if item.shown {
                    theme.text
                } else {
                    theme.text_muted
                })
                .single_line()
                .truncate()
                .shrink()
                .min_w(0.0)
                .grow(1.0),
        )
        .child(count)
        .child(if item.shown {
            close
        } else {
            close.group_opacity(0.0, 1.0)
        })
        .on_press_tx(move |state: &mut AppState, tx| activate_pressed(state, focus, tx))
        .on_middle_press(move |state: &mut AppState, tx| close_pressed(state, focus, tx))
        .on_secondary_press(move |state: &mut AppState, press, _| {
            state.open_context_menu(Some(focus), press);
        });
    if item.shown {
        chip = chip.shadow(
            theme::ACTIVE_SHADOW_Y,
            theme::ACTIVE_SHADOW_BLUR,
            theme.tab_active_shadow,
        );
    }
    if item.panes.iter().all(|id| state.tab_drag.is_hidden(*id)) {
        chip = chip.opacity(0.0).opacity_motion(Anim::INSTANT);
    }
    let chip = tab_drag_handler(chip, focus, item.panes.clone());
    track_hover(chip, item.panes[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_setting_folds_as_it_says() {
        use Fold::*;
        use SplitTabs::*;
        // Expanded never folds; Compact draws a chip, so its panes never fold either.
        for setting in [Expanded, Compact] {
            assert_eq!(fold(setting, false, false, 40.0, 4), Open);
        }
        assert_eq!(fold(Collapsed, true, false, 400.0, 2), Folded);
        assert_eq!(fold(Auto, true, false, 400.0, 2), Open);
        assert_eq!(fold(Auto, true, false, 180.0, 2), Folded);
        // Off screen, Auto and Collapsed rest until the pointer wakes the split.
        assert_eq!(fold(Auto, false, false, 400.0, 2), Resting);
        assert_eq!(fold(Collapsed, false, false, 400.0, 2), Resting);
        assert_eq!(fold(Auto, false, true, 400.0, 2), Open);
        assert_eq!(fold(Collapsed, false, true, 400.0, 2), Folded);
    }
}
