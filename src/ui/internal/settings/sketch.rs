// SPDX-License-Identifier: GPL-3.0-only

//! Live sketches of the window that the Sidebar and Split View settings sections preview. They
//! are plain shapes drawn from the current settings, not from the open tabs.

use elaris_ui::tok::{radius, space, type_};
use elaris_ui::{Color, El, col, el, oklch, row, text};

use crate::app::AppState;
use crate::ui::theme::{self, Theme};
use elaris_core::settings::{AddressBarPosition, SidebarSide};

const HEIGHT: f32 = 124.0;
const INSET: f32 = 8.0;
const ROW: f32 = 18.0;
const ROW_RADIUS: f32 = 6.0;
const ROW_PAD: f32 = 5.0;
const ICON: f32 = 10.0;
const LINE: f32 = 4.0;
const FIELD: f32 = 14.0;
/// The room a pane folded to its icon keeps.
const FOLDED: f32 = ICON + 2.0 * ROW_PAD;
/// Stand-in site colours for the sketched tabs' icons.
const SITES: [(f32, f32, f32); 5] = [
    (0.70, 0.16, 250.0),
    (0.75, 0.15, 60.0),
    (0.72, 0.15, 150.0),
    (0.68, 0.16, 310.0),
    (0.74, 0.12, 20.0),
];

fn site(index: usize) -> Color {
    let (l, c, h) = SITES[index];
    oklch(l, c, h)
}

/// The Sidebar section's preview: the window with its sidebar shown, and with it hidden.
pub(super) fn sidebar(state: &AppState, theme: &Theme) -> El {
    let side = state.settings.sidebar_side;
    let in_sidebar =
        !state.horizontal_tabs() && state.settings.address_bar == AddressBarPosition::Sidebar;
    // Hidden, the address bar keeps a toolbar unless the sidebar held it and the page fills.
    let fill = in_sidebar && !state.settings.collapsed_toolbar;
    pair(
        (
            window(side, Some(in_sidebar), !in_sidebar, false, theme),
            "Sidebar shown",
        ),
        (window(side, None, !fill, fill, theme), "Sidebar hidden"),
        None,
        theme,
    )
}

/// The Split View section's preview: two splits in the sidebar and in the tab strip, the first
/// on screen and the second off it, folded as the split title setting folds them.
pub(super) fn split(state: &AppState, theme: &Theme) -> El {
    let all_titles = state.settings.split_all_titles;
    let caption = format!(
        "{}. The ring marks the split on screen; the other split is off screen.",
        if all_titles {
            "In the sidebar, titles fold to icons when a split gets tight"
        } else {
            "Only the focused tab keeps its title"
        }
    );
    pair(
        (split_sidebar(all_titles, theme), "In the sidebar"),
        (split_strip(all_titles, theme), "In the tab strip"),
        Some(caption),
        theme,
    )
}

fn pair(left: (El, &str), right: (El, &str), caption: Option<String>, theme: &Theme) -> El {
    let figure = |(sketch, label): (El, &str)| {
        col()
            .w(0.0)
            .grow(1.0)
            .gap(space::S1 + 2.0)
            .items_center()
            .child(sketch)
            .child(text(label).font(type_::LABEL).color(theme.text_muted))
    };
    col()
        .w_full()
        .gap(space::S3)
        .child(
            row()
                .w_full()
                .gap(theme::PAGE_GROUP_PADDING)
                .child(figure(left))
                .child(figure(right)),
        )
        .children(caption.map(|caption| {
            text(caption)
                .font(type_::BODY)
                .color(theme.text_muted)
                .wrap()
        }))
}

/// The sketch's frame around `base`: the window, bordered like the page style picker's cards.
fn frame(base: El, theme: &Theme) -> El {
    base.w_full()
        .h(HEIGHT)
        .fill(theme.window)
        .radius(radius::LG)
        .clip_rounded(radius::LG)
        .border(1.0, theme.control_border)
        .a11y_hidden()
}

/// A text line `share` of its row's free width long.
fn line(share: f32, theme: &Theme) -> [El; 2] {
    [
        el().w(0.0)
            .grow(share)
            .h(LINE)
            .radius(LINE / 2.0)
            .fill(theme.text_muted),
        el().w(0.0).grow(1.0 - share),
    ]
}

fn icon(site_index: usize) -> El {
    el().size(ICON, ICON)
        .radius(ICON / 4.0)
        .fill(site(site_index))
}

fn tab(site_index: usize, share: f32, active: bool, theme: &Theme) -> El {
    row()
        .w_full()
        .h(ROW)
        .px(ROW_PAD)
        .gap(ROW_PAD)
        .center_y()
        .radius(ROW_RADIUS)
        .fill(if active {
            theme.tab_active
        } else {
            Color::TRANSPARENT
        })
        .child(icon(site_index))
        .children(line(share, theme))
}

fn address_field(theme: &Theme) -> El {
    el().w_full()
        .h(FIELD)
        .radius(ROW_RADIUS)
        .fill(theme.address_field)
        .border(1.0, theme.control_border)
}

fn page(rounded: bool, theme: &Theme) -> El {
    el().w_full()
        .grow(1.0)
        .fill(theme.page)
        .radius(if rounded { ROW_RADIUS + 2.0 } else { 0.0 })
}

/// Two panes side by side, as a split shows them.
fn split_page(theme: &Theme) -> El {
    row()
        .w_full()
        .grow(1.0)
        .gap(space::S1)
        .child(page(true, theme).w(0.0).h_full())
        .child(page(true, theme).w(0.0).h_full())
}

/// The window: `sidebar` holds whether it carries the address field, or is `None` when hidden.
fn window(
    side: SidebarSide,
    sidebar: Option<bool>,
    toolbar: bool,
    fill: bool,
    theme: &Theme,
) -> El {
    let toolbar = toolbar.then(|| {
        row()
            .w_full()
            .h(FIELD)
            .gap(space::S1 + 2.0)
            .center_y()
            .child(
                el().w(18.0)
                    .h(LINE + 1.0)
                    .radius(2.0)
                    .fill(theme.text_muted),
            )
            .child(address_field(theme).w(0.0).grow(1.0))
    });
    let content = col()
        .w(0.0)
        .grow(7.0)
        .h_full()
        .gap(space::S1 + 2.0)
        .children(toolbar)
        .child(page(!fill, theme));
    let mut frame = frame(row(), theme).padding(if fill { 0.0 } else { INSET });
    let Some(address) = sidebar else {
        return frame.child(content);
    };
    let sidebar = col()
        .w(0.0)
        .grow(3.0)
        .h_full()
        .padding(space::S1 + 2.0)
        .gap(space::S1 + 2.0)
        .children(address.then(|| address_field(theme)))
        .child(tab(0, 0.8, true, theme))
        .child(tab(1, 0.6, false, theme))
        .child(tab(2, 0.7, false, theme));
    if side == SidebarSide::Left {
        frame = frame.pl(0.0).child(sidebar).child(content);
    } else {
        frame = frame.pr(0.0).child(content).child(sidebar);
    }
    frame
}

/// One sketched pane of a split: its icon, and its title unless folded.
struct Pane {
    site: usize,
    titled: bool,
    focused: bool,
}

/// A split's row of panes divided by hairlines. `shown` raises it like the active tab, and rings
/// its focused pane.
fn split_row(panes: &[Pane], shown: bool, theme: &Theme) -> El {
    let mut group = row().h(ROW).center_y().radius(ROW_RADIUS).fill(if shown {
        theme.tab_active
    } else {
        theme.hover
    });
    for (index, pane) in panes.iter().enumerate() {
        if index > 0 {
            group = group.child(el().w(1.0).h(ROW - 8.0).fill(theme.separator));
        }
        let mut segment = row()
            .h_full()
            .px(ROW_PAD)
            .gap(ROW_PAD)
            .center_y()
            .radius(ROW_RADIUS)
            .child(icon(pane.site));
        segment = if pane.titled {
            segment.w(0.0).grow(1.0).children(line(0.8, theme))
        } else {
            segment.w(FOLDED)
        };
        if shown && pane.focused {
            segment = segment.border(1.0, theme.accent);
        }
        group = group.child(segment);
    }
    group
}

const ON_SCREEN: [usize; 2] = [0, 1];
const OFF_SCREEN: [usize; 3] = [2, 3, 4];

/// The two sketched splits, on screen then off, as the `sidebar` or the strip folds them with or
/// without `all_titles`.
fn splits(all_titles: bool, sidebar: bool, theme: &Theme) -> [El; 2] {
    // Mirrors `split_tabs::fold`: with all titles the sidebar folds by width alone, so only the
    // three-pane split folds there; the strip has room on screen and rests splits off it.
    let titled = |index: usize, shown: bool, panes: usize| {
        if !all_titles {
            index == 0
        } else if sidebar {
            panes < 3 || index == 0
        } else {
            shown
        }
    };
    let panes = |sites: &[usize], shown: bool| {
        sites
            .iter()
            .enumerate()
            .map(|(index, site)| Pane {
                site: *site,
                titled: titled(index, shown, sites.len()),
                focused: index == 0,
            })
            .collect::<Vec<_>>()
    };
    [
        split_row(&panes(&ON_SCREEN, true), true, theme),
        split_row(&panes(&OFF_SCREEN, false), false, theme),
    ]
}

fn split_sidebar(all_titles: bool, theme: &Theme) -> El {
    let [on, off] = splits(all_titles, true, theme);
    let list = col()
        .w(0.0)
        .grow(6.0)
        .h_full()
        .px(space::S2)
        .py(space::S1 + 2.0)
        .gap(space::S1 + 2.0)
        .child(tab(4, 0.6, false, theme))
        .child(on.w_full())
        .child(off.w_full())
        .child(tab(1, 0.5, false, theme));
    frame(row(), theme)
        .padding(INSET)
        .pl(0.0)
        .child(list)
        .child(split_page(theme).w(0.0).grow(4.0).h_full())
}

fn split_strip(all_titles: bool, theme: &Theme) -> El {
    let [on, off] = splits(all_titles, false, theme);
    // A split resting off screen keeps only its icons' room.
    let off = if all_titles {
        off
    } else {
        off.w(0.0).grow(1.0)
    };
    let on = on.w(0.0).grow(1.0);
    let strip = row()
        .w_full()
        .h(ROW)
        .gap(space::S1 + 2.0)
        .child(tab(4, 0.7, false, theme).w(52.0))
        .child(on)
        .child(off);
    frame(col(), theme)
        .padding(INSET)
        .gap(space::S1 + 2.0)
        .child(strip)
        .child(split_page(theme))
}
