// SPDX-License-Identifier: GPL-3.0-only

//! Two-row browser chrome using the shared browser, tab actions and drag gesture.

use std::collections::HashMap;

use crate::ui::components::menu::{Menu, MenuItem};
use elaris_ui::{Align, Cx, El, Side, Spring, Transition, Tx, col, el, row};

use super::sidebar::drag::PreviewItem;
use super::sidebar::tabs::{dim_if_asleep, end_button, tab_drag_handler, tab_icon, with_audio};
use super::sidebar::{header, hover};
use super::theme::{self, Theme};
use super::{downloads, icons};
use crate::app::{self, AppState};
use crate::tab::{Tab, TabId, TabSection};
use crate::ui::components::controls::{icon_button, row_button, row_button_titled, row_title};
use crate::ui::components::hover_highlight;
use crate::ui::components::rule::HAIRLINE;
use crate::ui::split_tabs::{self, SplitItem, Unit, units};
use elaris_core::settings::{PinnedClose, SplitTabs};

pub(crate) const SCROLL: &str = "horizontal-tabs-scroll";

pub(crate) fn tab_bar_visible(state: &AppState) -> bool {
    !state.browser.tabs().is_empty()
        || state.settings.open_tab_on_startup
        || state.settings.show_tab_strip_when_empty
}

pub(crate) fn key(id: TabId) -> String {
    format!("horizontal-tab-{}", id.raw())
}

pub(crate) fn reveal_active(state: &mut AppState, tx: &mut Tx) {
    if !state.horizontal_tabs() {
        state.sidebar.revealed_tab = None;
        state.sidebar.horizontal_strip_width = None;
        state.sidebar.overflow_menu_open = false;
    } else if !state.tab_drag.has_preview() {
        let active = state.browser.active_tab().and_then(|tab| {
            state
                .browser
                .tabs()
                .iter()
                .position(|other| other.id() == tab.id())
                .map(|index| (tab.id(), tab.section(), index))
        });
        if active != state.sidebar.revealed_tab {
            state.sidebar.revealed_tab = active;
            if let Some((id, _, _)) = active {
                tx.color_motion(theme::SELECTION_MOTION);
                tx.scroll_into_view_in(SCROLL, item_key(state, id));
            }
        }
    }
}

pub(super) fn view(
    state: &AppState,
    cx: &mut Cx<AppState>,
    theme: &Theme,
    overlays: &mut Vec<El>,
    native_glass_overlays: &mut Vec<(usize, u32)>,
    reduced: bool,
) -> El {
    let motion = if reduced {
        Spring::NONE
    } else {
        theme::TAB_REORDER_MOTION
    };
    let mut strip = row()
        .key("horizontal-tab-strip")
        .w_full()
        .h(theme::HORIZONTAL_STRIP_HEIGHT)
        .pr(theme::SIDEBAR_PADDING)
        .gap(theme::NAV_GAP)
        .center_y()
        .window_drag()
        .on_secondary_press(|state: &mut AppState, press, _| {
            state.open_context_menu(None, press);
        })
        .on_layout_tx(|state: &mut AppState, rect, tx| {
            if state.sidebar.horizontal_strip_width == Some(rect[2]) {
                tx.live_only();
            } else {
                state.sidebar.horizontal_strip_width = Some(rect[2]);
                state.sidebar.revealed_tab = None;
            }
        });
    #[cfg(elaris_ui = "macos")]
    let inset = cx.titlebar_inset();
    #[cfg(not(any(elaris_ui = "macos", elaris_ui = "linux")))]
    let inset = 0.0;
    #[cfg(not(elaris_ui = "linux"))]
    {
        strip = if inset > 0.0 {
            strip.child(header::window_controls(inset, theme))
        } else {
            strip.pl(theme::SIDEBAR_PADDING)
        };
    }
    #[cfg(elaris_ui = "linux")]
    let window_controls = {
        strip = strip.pl(theme::SIDEBAR_PADDING);
        header::linux_window_controls(state, theme)
    };
    #[cfg(elaris_ui = "linux")]
    let inset = (theme::ICON_BUTTON + theme::NAV_GAP) * window_controls.len() as f32;

    // Compact tabs share their row with the toolbar: navigation and the address bar lead, the
    // tabs follow, and downloads trail.
    let compact = state.compact_tabs();
    if !tab_bar_visible(state) {
        let navigation: Vec<_> = header::navigation(state, theme).collect();
        let address =
            super::omnibox::address_bar(state, cx, theme, reduced, overlays, native_glass_overlays);
        let mut trailing = vec![new_tab_button(theme)];
        trailing.extend(super::bookmarks::expand_button(state, theme));
        trailing.push(downloads::trigger(state, theme));
        #[cfg(elaris_ui = "linux")]
        let trailing_button_count = trailing.len() + window_controls.len();
        #[cfg(not(elaris_ui = "linux"))]
        let trailing_button_count = trailing.len();
        #[cfg(not(elaris_ui = "linux"))]
        let leading_width = if inset > 0.0 {
            inset
        } else {
            theme::SIDEBAR_PADDING
        };
        #[cfg(elaris_ui = "linux")]
        let leading_width = theme::SIDEBAR_PADDING;
        let navigation_width = navigation.len() as f32 * (theme::ICON_BUTTON + theme::NAV_GAP);
        let trailing_width = trailing_button_count as f32 * (theme::ICON_BUTTON + theme::NAV_GAP)
            + theme::SIDEBAR_PADDING;
        let window_width = cx
            .layout_size("window")
            .map_or(theme::WINDOW_MIN_SIZE.0, |size| size[0]);
        let minimum_left = leading_width + navigation_width + theme::NAV_GAP;
        let maximum_right = window_width - trailing_width - theme::NAV_GAP;
        let available = (maximum_right - minimum_left).max(0.0);
        let address_width = if state.settings.horizontal_address_bar_full_width {
            available
        } else {
            theme::COMPACT_ADDRESS_WIDTH.min(available)
        };
        let address_left = ((window_width - address_width) / 2.0).clamp(
            minimum_left,
            (maximum_right - address_width).max(minimum_left),
        );
        let address = if state.settings.horizontal_address_bar_full_width {
            address.grow(1.0)
        } else {
            address
                .absolute(
                    address_left,
                    (theme::HORIZONTAL_STRIP_HEIGHT - theme::HORIZONTAL_FIELD_HEIGHT) / 2.0,
                )
                .w(address_width)
                .min_w(address_width)
                .grow(0.0)
        };
        let mut top_row = row()
            .key("horizontal-navigation")
            .w_full()
            .h(theme::HORIZONTAL_STRIP_HEIGHT)
            .pr(theme::SIDEBAR_PADDING)
            .gap(theme::NAV_GAP)
            .center_y()
            .window_drag()
            .on_secondary_press(|state: &mut AppState, press, _| {
                state.open_context_menu(None, press);
            });
        #[cfg(not(elaris_ui = "linux"))]
        {
            top_row = if inset > 0.0 {
                top_row.child(header::window_controls(inset, theme))
            } else {
                top_row.pl(theme::SIDEBAR_PADDING)
            };
        }
        #[cfg(elaris_ui = "linux")]
        {
            top_row = top_row.pl(theme::SIDEBAR_PADDING);
        }
        top_row = top_row.children(navigation);
        let full_width = state.settings.horizontal_address_bar_full_width;
        if full_width {
            top_row = top_row.child(address).children(trailing);
            #[cfg(elaris_ui = "linux")]
            {
                top_row = top_row.children(window_controls);
            }
        } else {
            top_row = top_row
                .child(
                    el().key("horizontal-empty-drag-space")
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .window_drag(),
                )
                .children(trailing);
            #[cfg(elaris_ui = "linux")]
            {
                top_row = top_row.children(window_controls);
            }
            top_row = top_row.child(address);
        }
        return col()
            .key("horizontal-chrome")
            .w_full()
            .transition(if reduced {
                Transition::none()
            } else {
                Transition::opacity()
            })
            .child(top_row);
    }

    let mut toolbar = Vec::new();
    let mut trailing = Vec::new();
    if compact {
        toolbar.extend(header::navigation(state, theme));
        trailing.extend(super::bookmarks::expand_button(state, theme));
        trailing.push(downloads::trigger(state, theme));
    }
    // Each button in the strip takes its width and the gap after it; the address bar holds its
    // width so the tabs, not it, give way in a narrow window.
    let mut toolbar_width = (toolbar.len() + trailing.len().saturating_sub(1)) as f32
        * (theme::ICON_BUTTON + theme::NAV_GAP);
    if compact {
        toolbar.push(
            super::omnibox::address_bar(state, cx, theme, reduced, overlays, native_glass_overlays)
                .w(theme::COMPACT_ADDRESS_WIDTH)
                .min_w(theme::COMPACT_ADDRESS_WIDTH)
                .grow(0.0),
        );
        toolbar_width += theme::COMPACT_ADDRESS_WIDTH + theme::NAV_GAP;
    }

    let strip_width = state.sidebar.horizontal_strip_width.unwrap_or_else(|| {
        cx.layout_size("window")
            .map_or(theme::WINDOW_MIN_SIZE.0, |size| size[0])
    });
    #[cfg(not(elaris_ui = "linux"))]
    let leading = inset.max(theme::SIDEBAR_PADDING);
    #[cfg(elaris_ui = "linux")]
    let leading = inset + theme::SIDEBAR_PADDING;
    let gaps = if cfg!(elaris_ui = "linux") || inset == 0.0 {
        2.0
    } else {
        3.0
    };
    let viewport_width = strip_width
        - leading
        - theme::SIDEBAR_PADDING
        - theme::ICON_BUTTON
        - theme::ROW_PADDING
        - gaps * theme::NAV_GAP
        - toolbar_width;
    // Pinned tabs show only once there are some; tabs join them from the context menu. Private
    // windows keep no favourites, so they show no empty spot for them either.
    let sections: Vec<_> = TabSection::ORDER
        .into_iter()
        .map(|section| {
            (
                section,
                state.tab_drag.preview_items(state.browser.tabs(), section),
            )
        })
        .filter(|(section, items)| {
            *section == TabSection::Regular
                || !items.is_empty()
                || *section == TabSection::Favourite && !state.browser.private
        })
        .collect();
    let count = |section| {
        state
            .browser
            .tabs()
            .iter()
            .filter(|tab| tab.section() == section)
            .count()
    };
    let regular = count(TabSection::Regular);
    let joined = joined(state);
    // Full pinned tabs size like regular tabs, each followed by a gap.
    let full_pinned = if state.settings.horizontal_full_pinned_tabs {
        count(TabSection::Pinned)
    } else {
        0
    };
    let pinned_gaps = full_pinned as f32 * theme::TAB_GAP;
    let dividers = sections
        .windows(2)
        .filter(|pair| !pair[0].1.is_empty() && !pair[1].1.is_empty())
        .count();
    let divider_width = dividers as f32 * theme::HORIZONTAL_DIVIDER_SPACE;
    // Icon tabs, each followed by a gap, and the dividers keep their width as the strip narrows.
    // An empty section still takes its spot.
    let compact_width = sections
        .iter()
        .filter(|(section, _)| !full_tab(state, *section))
        .map(|(section, _)| {
            state
                .browser
                .tabs()
                .iter()
                .filter(|tab| tab.section() == *section)
                .map(|tab| icon_tab_width(state, tab, *section) + theme::TAB_GAP)
                .sum::<f32>()
                .max(theme::HORIZONTAL_EMPTY_SECTION)
        })
        .sum::<f32>()
        + divider_width;
    // A folded pane, or one stacked in a chip, keeps its width as the strip narrows.
    let min_width = |section| {
        state
            .browser
            .tabs()
            .iter()
            .filter(|tab| tab.section() == section && full_tab(state, section))
            .map(|tab| fixed_width(joined.get(&tab.id())).unwrap_or(theme::HORIZONTAL_TAB_MIN))
            .sum::<f32>()
    };
    let min_regular = (min_width(TabSection::Regular)
        + regular.saturating_sub(1) as f32 * theme::TAB_GAP)
        .max(theme::HORIZONTAL_EMPTY_SECTION)
        + min_width(TabSection::Pinned)
        + pinned_gaps;
    let overflow = compact_width + min_regular > viewport_width + 0.5;
    let reserve = if overflow {
        theme::ICON_BUTTON + theme::NAV_GAP
    } else {
        0.0
    };
    let widths = regular_widths(
        state,
        &joined,
        viewport_width - reserve - compact_width - min_regular,
    );
    let width_of = |section, items: &[PreviewItem]| {
        let tabs = items
            .iter()
            .map(|item| item_width(state, section, *item, &widths))
            .sum::<f32>();
        let gaps = match section {
            TabSection::Favourite | TabSection::Pinned => items.len(),
            TabSection::Regular => items.len().saturating_sub(1),
        } as f32
            * theme::TAB_GAP;
        (tabs + gaps).max(theme::HORIZONTAL_EMPTY_SECTION)
    };
    let regular_width = state
        .browser
        .tabs()
        .iter()
        .filter(|tab| full_tab(state, tab.section()))
        .map(|tab| widths[&tab.id()])
        .sum::<f32>()
        + regular.saturating_sub(1) as f32 * theme::TAB_GAP
        + pinned_gaps;
    let committed_width = compact_width + regular_width.max(theme::HORIZONTAL_EMPTY_SECTION);
    let preview_width = sections
        .iter()
        .map(|(section, items)| width_of(*section, items))
        .sum::<f32>()
        + divider_width;
    // Keep the viewport from contracting beneath the pointer when a drag removes a tab.
    let content_width = committed_width.max(preview_width);
    let mut content = row()
        .key("horizontal-tab-sections")
        .role("tablist")
        .label("Tabs")
        .h(theme::HORIZONTAL_TAB_HEIGHT)
        .center_y();
    for (index, (section, items)) in sections.iter().enumerate() {
        if index > 0 && !items.is_empty() && !sections[index - 1].1.is_empty() {
            content = content.child(divider(*section, theme));
        }
        content = content.child(section_view(state, *section, items, &widths, motion, theme));
    }
    let live = state.tab_drag.scroll_live();
    strip = strip
        .children(toolbar)
        .child(
            row()
                .key(SCROLL)
                .w(content_width)
                .min_w(0.0)
                .shrink()
                .h_full()
                .center_y()
                .window_drag()
                .scroll_x()
                .scroll_edge_fade(theme::SIDEBAR_PADDING)
                .on_layout_tx(move |state: &mut AppState, rect, tx| {
                    state.tab_drag.set_horizontal_viewport(rect);
                    reveal_active(state, tx);
                    if !overflow && state.sidebar.overflow_menu_open {
                        state.sidebar.overflow_menu_open = false;
                    } else {
                        tx.live_only();
                    }
                })
                .on_scroll_offset(move |position| {
                    live.set([position.offset[0], position.max[0]]);
                })
                .on_secondary_press(|state: &mut AppState, press, _| {
                    state.open_context_menu(None, press)
                })
                .child(content),
        )
        .child(new_tab_button(theme));
    if overflow {
        strip = strip.child(overflow_menu(state, cx, theme, overlays));
    }
    strip = strip.child(
        el().key("horizontal-window-drag")
            .grow(1.0)
            .min_w(theme::ROW_PADDING)
            .h_full()
            .window_drag()
            .on_secondary_press(|state: &mut AppState, press, _| {
                state.open_context_menu(None, press);
            }),
    );
    strip = strip.children(trailing);
    #[cfg(elaris_ui = "linux")]
    {
        strip = strip.children(window_controls);
    }

    let chrome = col()
        .key("horizontal-chrome")
        .w_full()
        .transition(if reduced {
            Transition::none()
        } else {
            Transition::opacity()
        })
        .child(strip.arrives_whole());
    if compact {
        chrome
    } else {
        chrome.child(navigation(
            state,
            cx,
            theme,
            overlays,
            native_glass_overlays,
            reduced,
        ))
    }
}

fn new_tab_button(theme: &Theme) -> El {
    icon_button(
        "new-tab",
        "New Tab",
        &icons::PLUS,
        theme::ICON_BUTTON,
        theme,
    )
    .shortcut_hint("cmd+t")
    .on_press_tx(app::new_tab)
}

/// The toolbar row below the tab strip: navigation, the address bar, and downloads.
fn navigation(
    state: &AppState,
    cx: &mut Cx<AppState>,
    theme: &Theme,
    overlays: &mut Vec<El>,
    native_glass_overlays: &mut Vec<(usize, u32)>,
    reduced: bool,
) -> El {
    row()
        .key("horizontal-navigation")
        .w_full()
        .h(theme::HORIZONTAL_NAV_HEIGHT)
        .px(theme::SIDEBAR_PADDING)
        .gap(theme::NAV_GAP)
        .center_y()
        .window_drag()
        .children(navigation_contents(
            state,
            cx,
            theme,
            overlays,
            native_glass_overlays,
            reduced,
        ))
}

fn navigation_contents(
    state: &AppState,
    cx: &mut Cx<AppState>,
    theme: &Theme,
    overlays: &mut Vec<El>,
    native_glass_overlays: &mut Vec<(usize, u32)>,
    reduced: bool,
) -> Vec<El> {
    let mut contents: Vec<_> = header::navigation(state, theme).collect();
    contents.push(super::omnibox::address_bar(
        state,
        cx,
        theme,
        reduced,
        overlays,
        native_glass_overlays,
    ));
    contents.extend(super::bookmarks::expand_button(state, theme));
    contents.push(downloads::trigger(state, theme));
    contents
}

fn overflow_menu(state: &AppState, cx: &Cx<AppState>, theme: &Theme, overlays: &mut Vec<El>) -> El {
    let trigger = icon_button(
        "tab-overflow",
        "Hidden tabs",
        &icons::CHEVRON_DOWN,
        theme::ICON_BUTTON,
        theme,
    )
    .on_press(|state: &mut AppState| {
        state.sidebar.overflow_menu_open = !state.sidebar.overflow_menu_open;
        hover::dismiss(state);
    });
    let open = state.sidebar.overflow_menu_open;
    let mut menu = Menu::new("tab-overflow")
        .trigger(trigger)
        .placement(Side::Bottom, Align::End)
        .min_width(theme::HORIZONTAL_TAB_MAX)
        .open(open)
        .on_close(|state: &mut AppState| state.sidebar.overflow_menu_open = false);
    if open && let Some([left, _, width, _]) = cx.window_layout(SCROLL) {
        let right = left + width;
        let active = state.browser.active_tab().map(Tab::id);
        for tab in state.browser.tabs() {
            let id = tab.id();
            if cx
                .window_layout(&item_key(state, id))
                .is_some_and(|rect| rect[0] >= left - 0.5 && rect[0] + rect[2] <= right + 0.5)
            {
                continue;
            }
            menu = menu.item(
                MenuItem::new(tab.label())
                    .lead(tab_icon(state, tab, active == Some(id), theme::ICON, theme))
                    .checked(active == Some(id))
                    .on_select_tx(move |state: &mut AppState, tx| {
                        state.sidebar.overflow_menu_open = false;
                        state.activate(id);
                        tx.scroll_into_view_in(SCROLL, key(id));
                        tx.focus(super::viewport::focus_key(&state.browser), false);
                    }),
            );
        }
    }
    menu.build(state, theme, overlays)
}

/// How a tab of a split joined into one item draws in the strip. Icon sections hold a split as a
/// capsule of icons; full tabs as a row of segments, or a chip in the compact bar or when Split
/// tabs is Compact.
#[derive(Clone, Copy)]
enum Joined {
    Capsule,
    Segment { folded: bool },
    ChipLead,
    ChipPane,
}

fn joined(state: &AppState) -> HashMap<TabId, Joined> {
    let chips = state.compact_tabs() || state.settings.split_tabs == SplitTabs::Compact;
    let mut joined = HashMap::new();
    for split in state.browser.splits() {
        let Some(section) = split
            .tabs()
            .next()
            .and_then(|id| state.browser.tab(id))
            .map(Tab::section)
        else {
            continue;
        };
        let Some(item) = split
            .tabs()
            .next()
            .and_then(|id| SplitItem::find(state, section, id))
        else {
            continue;
        };
        let fold = strip_fold(state, &item);
        for (index, id) in item.panes.iter().copied().enumerate() {
            let layout = if !full_tab(state, section) {
                Joined::Capsule
            } else if !chips {
                Joined::Segment {
                    folded: fold.folds(id, item.focus),
                }
            } else if index == 0 {
                Joined::ChipLead
            } else {
                Joined::ChipPane
            };
            joined.insert(id, layout);
        }
    }
    joined
}

/// How a split's segments fold in the strip: the pointer never wakes a resting split there, only
/// a click on it does.
fn strip_fold(state: &AppState, item: &SplitItem) -> split_tabs::Fold {
    split_tabs::fold(
        state.settings.split_tabs,
        item.shown,
        false,
        f32::INFINITY,
        item.panes.len(),
    )
}

/// The width a joined tab keeps however wide the strip is. With the gap after it, a chip's
/// stacked pane adds one overlapped favicon to the chip.
fn fixed_width(joined: Option<&Joined>) -> Option<f32> {
    match joined? {
        Joined::Segment { folded: true } => Some(theme::SPLIT_FOLDED_PANE),
        Joined::ChipPane => {
            Some(theme::SPLIT_CHIP_ICON + theme::SPLIT_CHIP_OVERLAP - theme::TAB_GAP)
        }
        Joined::Capsule | Joined::Segment { folded: false } | Joined::ChipLead => None,
    }
}

/// The key of the element that shows `id` in the strip: its own, or its split's chip.
fn item_key(state: &AppState, id: TabId) -> String {
    match joined(state).get(&id) {
        Some(Joined::ChipLead | Joined::ChipPane) => state
            .browser
            .tab(id)
            .and_then(|tab| split_tabs::members(state, tab.section(), id))
            .map_or_else(|| key(id), |panes| split_tabs::group_key(panes[0])),
        _ => key(id),
    }
}

fn regular_widths(
    state: &AppState,
    joined: &HashMap<TabId, Joined>,
    spare: f32,
) -> HashMap<TabId, f32> {
    let tabs = state.browser.tabs();
    let mut preferred = state.sidebar.preferred_tab_widths.borrow_mut();
    let freeze = state.tab_drag.has_preview();
    let mut widths = HashMap::with_capacity(tabs.len());
    let mut extra = 0.0;
    for tab in tabs {
        let id = tab.id();
        let width = if freeze || tab.loading {
            preferred
                .get(&id)
                .copied()
                .unwrap_or_else(|| preferred_width(tab.label()))
        } else {
            preferred_width(tab.label())
        };
        preferred.insert(id, width);
        widths.insert(id, width);
        if full_tab(state, tab.section()) && fixed_width(joined.get(&id)).is_none() {
            extra += width - theme::HORIZONTAL_TAB_MIN;
        }
    }
    preferred.retain(|id, _| widths.contains_key(id));
    let fraction = if extra > 0.0 {
        (spare / extra).clamp(0.0, 1.0)
    } else {
        0.0
    };
    for (id, width) in &mut widths {
        *width = fixed_width(joined.get(id))
            .unwrap_or(theme::HORIZONTAL_TAB_MIN + (*width - theme::HORIZONTAL_TAB_MIN) * fraction);
    }
    widths
}

fn preferred_width(title: &str) -> f32 {
    use elaris_ui::tok::space;
    // Approximate the single-line label in points. Rune truncates the actual shaped text.
    let label = title
        .chars()
        .take(32)
        .map(|ch| match ch {
            'i' | 'l' | 'I' | ' ' | '.' | ':' | '!' => space::S1,
            'm' | 'w' | 'M' | 'W' => space::S3,
            ch if ch.is_ascii() => space::S2,
            _ => theme::ICON,
        })
        .sum::<f32>();
    let chrome =
        theme::ICON + theme::CLOSE_BUTTON + 1.5 * theme::ROW_PADDING + 2.0 * theme::ROW_GAP;
    (label + chrome).clamp(theme::HORIZONTAL_TAB_MIN, theme::HORIZONTAL_TAB_MAX)
}

/// Whether `section` shows its tabs with titles; the others show only their icons.
fn full_tab(state: &AppState, section: TabSection) -> bool {
    section == TabSection::Regular
        || section == TabSection::Pinned && state.settings.horizontal_full_pinned_tabs
}

/// Whether `tab`, shown as its icon in `section`, grows to hold a button: a pinned tab away from
/// its pinned page holds its back arrow, and a hovered one holds its close button when closing it
/// really closes it. A split's capsule holds neither: its back badge sits on the icon.
fn icon_tab_widens(state: &AppState, tab: &Tab, section: TabSection) -> bool {
    (section == TabSection::Pinned && tab.left_pinned_page()
        || state.settings.pinned_close == PinnedClose::Close
            && hover_highlight::hovered(state, &key(tab.id())))
        && split_tabs::members(state, section, tab.id()).is_none()
}

fn icon_tab_width(state: &AppState, tab: &Tab, section: TabSection) -> f32 {
    if icon_tab_widens(state, tab, section) {
        theme::HORIZONTAL_AWAY_TAB
    } else {
        theme::HORIZONTAL_COMPACT_TAB
    }
}

fn item_width(
    state: &AppState,
    section: TabSection,
    item: PreviewItem,
    widths: &HashMap<TabId, f32>,
) -> f32 {
    let id = match item {
        PreviewItem::Tab(id) => id,
        PreviewItem::SourceSlot(id) | PreviewItem::DropSlot(id, _) => {
            // A dragged split's slot keeps the room of all its panes.
            let members = state.tab_drag.members(id);
            if members.len() > 1 {
                return members
                    .iter()
                    .map(|member| item_width(state, section, PreviewItem::Tab(*member), widths))
                    .sum::<f32>()
                    + (members.len() - 1) as f32 * theme::TAB_GAP;
            }
            id
        }
    };
    if full_tab(state, section) {
        return widths
            .get(&id)
            .copied()
            .unwrap_or(theme::HORIZONTAL_TAB_MIN);
    }
    state
        .browser
        .tab(id)
        .map_or(theme::HORIZONTAL_COMPACT_TAB, |tab| {
            icon_tab_width(state, tab, section)
        })
}

/// The hairline before `section`, which sets it apart from the one before, as in the sidebar.
fn divider(section: TabSection, theme: &Theme) -> El {
    el().key(match section {
        TabSection::Favourite => "horizontal-divider-favourites",
        TabSection::Pinned => "horizontal-divider-pinned",
        TabSection::Regular => "horizontal-divider-regular",
    })
    .w(HAIRLINE)
    .h(theme::HORIZONTAL_DIVIDER_HEIGHT)
    .mr(theme::HORIZONTAL_DIVIDER_SPACE - HAIRLINE)
    .fill(theme.overlay_border)
    .a11y_hidden()
}

fn section_view(
    state: &AppState,
    section: TabSection,
    items: &[PreviewItem],
    widths: &HashMap<TabId, f32>,
    motion: Spring,
    theme: &Theme,
) -> El {
    let mut group = row()
        .key(match section {
            TabSection::Favourite => "horizontal-favourites",
            TabSection::Pinned => "horizontal-pinned",
            TabSection::Regular => "horizontal-regular",
        })
        .h(theme::HORIZONTAL_TAB_HEIGHT)
        .min_w(theme::HORIZONTAL_EMPTY_SECTION)
        .pr(if section != TabSection::Regular {
            theme::TAB_GAP
        } else {
            0.0
        })
        .gap(theme::TAB_GAP)
        .on_layout_tx(move |state: &mut AppState, rect, tx| {
            state.tab_drag.set_section_rect(section, rect);
            // The Pinned section leaves the strip with its last tab; Regular then lays out again.
            if section == TabSection::Regular
                && !state
                    .browser
                    .tabs()
                    .iter()
                    .any(|tab| tab.section() == TabSection::Pinned)
            {
                state.tab_drag.forget_section_rect(TabSection::Pinned);
            }
            tx.live_only();
        });

    if items.is_empty() && state.tab_drag.has_preview() {
        group = group.child(
            el().size(theme::HORIZONTAL_EMPTY_SECTION / 2.0, theme::CLOSE_BUTTON)
                .radius(theme::ROW_RADIUS)
                .fill(theme.hover)
                .a11y_hidden(),
        );
    }
    let units = units(state, section, items);
    for (index, unit) in units.iter().enumerate() {
        let (element, width) = match unit {
            Unit::Split(item) => {
                let width = item
                    .panes
                    .iter()
                    .map(|id| item_width(state, section, PreviewItem::Tab(*id), widths))
                    .sum::<f32>()
                    + (item.panes.len() - 1) as f32 * theme::TAB_GAP;
                (split_view(state, section, item, theme), width)
            }
            Unit::Item(item) => (
                item_view(state, section, *item, theme),
                item_width(state, section, *item, widths),
            ),
        };
        let Some(element) = element else {
            continue;
        };
        group = group.child(
            element
                .size(width, theme::HORIZONTAL_TAB_HEIGHT)
                .position_in_set(index + 1, units.len())
                .motion(motion)
                .animate_layout(),
        );
    }
    group
}

fn item_view(
    state: &AppState,
    section: TabSection,
    item: PreviewItem,
    theme: &Theme,
) -> Option<El> {
    Some(match item {
        PreviewItem::Tab(id) => tab_view(state, state.browser.tab(id)?, theme),
        PreviewItem::SourceSlot(id) => held_slot(state, el().key(key(id)), id),
        PreviewItem::DropSlot(id, same_section) => {
            let slot = el()
                .key(if same_section {
                    key(id)
                } else {
                    format!("{}-drop", key(id))
                })
                .radius(theme::ROW_RADIUS)
                .fill(theme.tab_drop_indicator)
                .opacity(0.38)
                .on_layout_tx(move |state: &mut AppState, rect, tx| {
                    state.tab_drag.record_placeholder(section, rect);
                    tx.live_only();
                });
            if same_section {
                held_slot(state, slot, id)
            } else {
                slot
            }
        }
    })
}

/// The slot of the dragged tab, which keeps holding the press. A dragged split's slot stays under
/// its group's key, so the press keeps its path when the split stops being drawn as one item.
fn held_slot(state: &AppState, slot: El, id: TabId) -> El {
    let members = state.tab_drag.members(id);
    let group = (members.len() > 1).then(|| split_tabs::group_key(members[0]));
    let slot = tab_drag_handler(slot.w_full().h_full(), id, members);
    match group {
        Some(key) => row().key(key).child(slot),
        None => slot,
    }
}

/// A split joined into one item: a capsule of icons, a row of segments, or a chip.
fn split_view(
    state: &AppState,
    section: TabSection,
    item: &SplitItem,
    theme: &Theme,
) -> Option<El> {
    let panes = item.panes.clone();
    let record = move |state: &mut AppState, rect, tx: &mut Tx| {
        if state.tab_drag.record_group_rect(section, &panes, rect) {
            tx.animated();
            tx.motion(theme::TAB_REORDER_MOTION);
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            tx.live_only();
        }
    };
    let joined = joined(state);
    let layout = joined.get(&item.panes[0]).copied()?;
    if matches!(layout, Joined::ChipLead | Joined::ChipPane) {
        let panes = item.panes.clone();
        return Some(
            split_tabs::chip(
                state,
                item,
                theme::HORIZONTAL_TAB_HEIGHT,
                theme::HORIZONTAL_TAB_RADIUS,
                theme,
            )
            .role("tab")
            .checked(item.shown)
            .on_layout_tx(move |state: &mut AppState, rect, tx| {
                // Each pane stands where the chip does, so drops land before or after all of it.
                for id in &panes {
                    state.tab_drag.record_tab_rect(section, *id, rect);
                }
                record(state, rect, tx);
            }),
        );
    }
    let capsule = matches!(layout, Joined::Capsule);
    let inset = if capsule { 2.0 } else { theme::SPLIT_INSET };
    let mut group = row()
        .key(item.key())
        .h(theme::HORIZONTAL_TAB_HEIGHT)
        .px(inset)
        .gap(if capsule { 1.0 } else { theme::SPLIT_PANE_GAP })
        .center_y()
        .radius(theme::HORIZONTAL_TAB_RADIUS)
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
    let reorder = split_tabs::motion(state, theme::TAB_REORDER_MOTION);
    let lit = |id: TabId| id == item.focus || hover_highlight::hovered(state, &key(id));
    let mut previous = None;
    for id in item.panes.iter().copied() {
        let Some(tab) = state.browser.tab(id) else {
            continue;
        };
        let active = state.browser.active_tab().is_some_and(|tab| tab.id() == id);
        let folded = match joined.get(&id) {
            Some(Joined::Segment { folded }) => *folded,
            _ => true,
        };
        let color = if active { theme.text } else { theme.text_muted };
        let mut pane = if capsule {
            el().key(key(id)).center().child(split_tabs::badged_icon(
                state,
                tab,
                active,
                theme::ICON,
                theme,
            ))
        } else {
            let icon = if folded {
                split_tabs::badged_icon(state, tab, active, theme::ICON, theme)
            } else {
                tab_icon(state, tab, active, theme::ICON, theme)
            };
            let title = row_title(tab.label(), color)
                .opacity(if folded { 0.0 } else { 1.0 })
                .opacity_motion(split_tabs::motion(state, theme::TAB_PRESENCE_MOTION));
            let end = if folded {
                split_tabs::folded_close(state, tab, theme)
            } else {
                end_button(state, tab, section, active, theme)
            };
            row_button_titled(
                &key(id),
                with_audio(icon, tab, active, theme),
                tab.label(),
                title,
                theme,
            )
            .hover_group()
            .children(end)
        };
        pane = pane
            .h(theme::HORIZONTAL_TAB_HEIGHT - 2.0 * inset)
            .radius(theme::HORIZONTAL_TAB_RADIUS - inset)
            .continuous_corners()
            .min_w(0.0)
            .motion(reorder)
            .animate_layout();
        pane = if folded && !capsule {
            pane.w(theme::SPLIT_FOLDED_PANE)
                .min_w(theme::SPLIT_FOLDED_PANE)
                .grow(0.0)
        } else {
            pane.w(0.0).grow(1.0)
        };
        if item.shown && id == item.focus {
            pane = pane.fill(theme.address_field);
        }
        if let Some(previous) = previous {
            pane = pane.child(split_tabs::separator(
                state,
                !lit(previous) && !lit(id),
                5.0,
                theme,
            ));
        }
        previous = Some(id);
        group = group.child(tab_actions(
            dim_if_asleep(pane, tab),
            state,
            tab,
            active,
            item.panes.clone(),
        ));
    }
    Some(group)
}

fn tab_view(state: &AppState, tab: &Tab, theme: &Theme) -> El {
    let id = tab.id();
    let active = state.browser.active_tab().is_some_and(|tab| tab.id() == id);
    let section = tab.section();
    let label = tab.label();
    let icon = tab_icon(state, tab, active, theme::ICON, theme);
    let mut tile = if full_tab(state, section) {
        row_button(
            &key(id),
            with_audio(icon, tab, active, theme),
            label,
            if active { theme.text } else { theme.text_muted },
            theme,
        )
        .hover_group()
        .children(end_button(state, tab, section, active, theme))
    } else if icon_tab_widens(state, tab, section)
        && let Some(button) = end_button(state, tab, section, true, theme)
    {
        // The icon keeps the spot it has at rest, and the button follows it.
        row()
            .key(key(id))
            .center_y()
            .pl((theme::HORIZONTAL_COMPACT_TAB - theme::ICON) / 2.0)
            .pr((theme::HORIZONTAL_TAB_HEIGHT - theme::CLOSE_BUTTON) / 2.0)
            .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
            .child(icon)
            .child(el().grow(1.0))
            .child(button)
    } else {
        el().key(key(id))
            .center()
            .radius(theme::ROW_RADIUS)
            .continuous_corners()
            .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
            .child(icon)
    };
    tile = dim_if_asleep(
        tile.radius(theme::HORIZONTAL_TAB_RADIUS)
            .continuous_corners(),
        tab,
    );
    if active {
        tile = tile.fill(theme.tab_active).shadow(
            theme::ACTIVE_SHADOW_Y,
            theme::ACTIVE_SHADOW_BLUR,
            theme.tab_active_shadow,
        );
    } else if state.tab_selected(id) {
        tile = tile.fill(theme.tab_drag);
    } else if section == TabSection::Favourite {
        tile = tile.fill(theme.address_field);
    }
    if split_tabs::scattered(state, id) {
        tile = tile.child(
            row()
                .pin(
                    Some(0.0),
                    None,
                    Some(0.0),
                    Some(theme::HORIZONTAL_SPLIT_MARKER_HEIGHT),
                )
                .justify_center()
                .inert()
                .a11y_hidden()
                .child(
                    el().key(format!("split-tab-marker-{}", id.raw()))
                        .size(theme::ICON, theme::HORIZONTAL_SPLIT_MARKER_HEIGHT)
                        .radius(theme::HORIZONTAL_SPLIT_MARKER_HEIGHT / 2.0)
                        .fill(if active {
                            theme.accent
                        } else {
                            theme.text_muted
                        }),
                ),
        );
    }
    tab_actions(tile, state, tab, active, vec![id])
}

/// What every tab in the strip answers to: its label and role, presses, its place for drops,
/// dragging `members` with it, and the hover preview.
fn tab_actions(tile: El, state: &AppState, tab: &Tab, active: bool, members: Vec<TabId>) -> El {
    let id = tab.id();
    let section = tab.section();
    let mut tile = tile;
    if state.tab_drag.is_hidden(id) {
        tile = tile.opacity(0.0).opacity_motion(elaris_ui::Anim::INSTANT);
    }
    let tile = tile
        .label(tab.label())
        .role("tab")
        .checked(active)
        .focusable(true)
        .on_press_tx(move |state: &mut AppState, tx| {
            super::sidebar::tabs::activate_pressed(state, id, tx);
        })
        .on_middle_press(move |state: &mut AppState, tx| {
            super::sidebar::tabs::close_pressed(state, id, tx);
        })
        .on_secondary_press(move |state: &mut AppState, press, _| {
            state.open_context_menu(Some(id), press)
        })
        .on_layout_tx(move |state: &mut AppState, rect, tx| {
            let settled = state.tab_drag.record_tab_rect(section, id, rect);
            if settled {
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
                tx.wake_after(std::time::Duration::ZERO);
            } else {
                tx.live_only();
            }
        });
    hover::attach(tab_drag_handler(tile, id, members), id)
}
