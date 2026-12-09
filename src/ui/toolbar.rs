// SPDX-License-Identifier: GPL-3.0-only

//! The toolbar's buttons in the two areas the settings keep, and Customize Toolbar: the page
//! area becomes a workbench of every button, dragged onto the toolbar or back off it.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, Icon, PayloadHover, PointerEvent, Tx, col, el, icon, row, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::{self, AppState};
use crate::ui::components::controls;
use crate::ui::icons;
use crate::ui::sidebar::header;
use crate::ui::theme::{self, Theme};
use elaris_core::settings::{ToolbarArea, ToolbarItem};

/// Customize Toolbar, while open in a window.
#[derive(Debug, Default)]
pub(crate) struct Customizing {
    /// The sidebar was hidden when customizing began, so it hides again at the end.
    pub(crate) sidebar_was_hidden: bool,
    /// The button being dragged, and the pointer in window points once a target has seen it.
    dragging: Option<(Dragged, Option<[f32; 2]>)>,
    /// Where a drop would place the dragged button.
    drop: Option<(ToolbarArea, usize)>,
}

impl Customizing {
    pub(crate) fn new(sidebar_was_hidden: bool) -> Self {
        Self {
            sidebar_was_hidden,
            ..Self::default()
        }
    }
}

/// A button on its way somewhere, and the area it left: `None` from the workbench.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dragged {
    item: ToolbarItem,
    from: Option<ToolbarArea>,
}

/// The rows an area sits in: the vertical layout's header and sidebar, where a space fills
/// the room left over, or a horizontal toolbar, which has no room to spare and drops spaces.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Bar {
    Vertical,
    Horizontal,
}

/// The workbench's groups of tiles, in order.
const GROUPS: [(&str, &[ToolbarItem]); 4] = [
    (
        "Navigation",
        &[ToolbarItem::Back, ToolbarItem::Forward, ToolbarItem::Reload],
    ),
    (
        "Tabs and pages",
        &[
            ToolbarItem::NewTab,
            ToolbarItem::Bookmarks,
            ToolbarItem::History,
        ],
    ),
    ("Tools", &[ToolbarItem::Downloads, ToolbarItem::Settings]),
    ("Layout", &[ToolbarItem::SidebarToggle, ToolbarItem::Space]),
];

const TILE: f32 = 88.0;
const DROP_LINE: f32 = 2.0;

/// One area's buttons in a row, or `None` for an empty area outside Customize Toolbar. While
/// customizing, the buttons drag and take drops, the row takes drops past its buttons, and an
/// empty area keeps a slot to drop into. `layer` holds the bookmarks menu.
pub(in crate::ui) fn area(
    state: &AppState,
    theme: &Theme,
    area: ToolbarArea,
    bar: Bar,
    layer: &mut Vec<El>,
) -> Option<El> {
    let items = state.settings.toolbar.area(area);
    let Some(customizing) = &state.toolbar_customize else {
        let buttons: Vec<_> = items
            .iter()
            .filter_map(|&item| button(state, theme, item, area, bar, layer))
            .collect();
        return (!buttons.is_empty()).then(|| area_row(area, bar).children(buttons));
    };
    let drop = customizing.drop;
    let dragging = customizing.dragging.map(|(dragged, _)| dragged);
    let last = items.len();
    let mut row = area_row(area, bar);
    for (index, &item) in items.iter().enumerate() {
        let dragged = Dragged {
            item,
            from: Some(area),
        };
        let button = customize_button(theme, item, area, bar);
        let mut button =
            drags(button, dragged).opacity(if dragging == Some(dragged) { 0.35 } else { 1.0 });
        if drop == Some((area, index)) {
            button = button.child(drop_line(theme, true));
        }
        if index + 1 == last && drop == Some((area, last)) {
            button = button.child(drop_line(theme, false));
        }
        row = row.child(takes_drops(button, area, move |point| {
            index + usize::from(point.x > point.w / 2.0)
        }));
    }
    if items.is_empty() {
        let over = drop == Some((area, 0));
        row = row.child(
            el().key(format!("toolbar-{}-slot", area.config_key()))
                .size(theme::ICON_BUTTON, theme::ICON_BUTTON)
                .radius(theme::ICON_BUTTON_RADIUS)
                .border(
                    1.0,
                    if over {
                        theme.tab_drop_indicator
                    } else {
                        theme.control_border
                    },
                )
                .label("Empty toolbar area"),
        );
    }
    Some(takes_drops(row, area, move |_| last))
}

/// How many button widths `area` takes in `bar`, for rows that lay out by measure.
pub(in crate::ui) fn area_buttons(state: &AppState, area: ToolbarArea, bar: Bar) -> usize {
    let items = state.settings.toolbar.area(area);
    if state.toolbar_customize.is_some() {
        return items.len().max(1);
    }
    items.iter().filter(|&&item| shows(item, bar)).count()
}

/// Whether `bar` draws `item` outside Customize Toolbar. Only the sidebar has room for a space
/// and a sidebar to toggle.
fn shows(item: ToolbarItem, bar: Bar) -> bool {
    bar == Bar::Vertical || !matches!(item, ToolbarItem::Space | ToolbarItem::SidebarToggle)
}

fn area_row(area: ToolbarArea, bar: Bar) -> El {
    let row = row()
        .key(format!("toolbar-{}", area.config_key()))
        .h(theme::ICON_BUTTON)
        .gap(theme::NAV_GAP)
        .center_y();
    // The sidebar's rows have room for a space to fill: all of the bottom row, and what the
    // top row's other buttons leave.
    match (bar, area) {
        (Bar::Vertical, ToolbarArea::End) => row.w_full(),
        (Bar::Vertical, ToolbarArea::Start) => row.grow(1.0).min_w(0.0),
        (Bar::Horizontal, _) => row,
    }
}

fn button(
    state: &AppState,
    theme: &Theme,
    item: ToolbarItem,
    area: ToolbarArea,
    bar: Bar,
    layer: &mut Vec<El>,
) -> Option<El> {
    if !shows(item, bar) {
        return None;
    }
    let plain =
        |key, glyph| controls::icon_button(key, item.label(), glyph, theme::ICON_BUTTON, theme);
    Some(match item {
        ToolbarItem::SidebarToggle => header::toggle_button(state, theme),
        ToolbarItem::Back | ToolbarItem::Forward | ToolbarItem::Reload => {
            header::navigation_button(state, theme, item)
        }
        ToolbarItem::NewTab => plain("toolbar-new-tab", &icons::PLUS)
            .shortcut_hint("cmd+t")
            .on_press_tx(app::new_tab),
        ToolbarItem::Downloads => crate::ui::downloads::trigger(state, theme),
        ToolbarItem::Bookmarks => {
            // The sidebar's bottom row opens its menu upward; every other row sits at the top.
            let up = bar == Bar::Vertical && area == ToolbarArea::End;
            crate::ui::bookmarks::toolbar_button(state, theme, layer, up)
        }
        ToolbarItem::History => {
            plain("toolbar-history", &icons::HISTORY).on_press_tx(app::open_history)
        }
        ToolbarItem::Settings => {
            plain("sidebar-settings", &icons::SETTINGS).on_press_tx(app::open_settings)
        }
        ToolbarItem::Space => el()
            .key(key(item, area))
            .min_w(theme::HEADER_GROUP_GAP - theme::NAV_GAP)
            .grow(1.0),
    })
}

/// The key of `item` in `area`'s row, naming the area for a space, which each area holds.
fn key(item: ToolbarItem, area: ToolbarArea) -> String {
    if item.per_area() {
        format!("toolbar-{}-{}", item.config_key(), area.config_key())
    } else {
        format!("toolbar-{}", item.config_key())
    }
}

fn glyph(item: ToolbarItem) -> Option<&'static Icon> {
    Some(match item {
        ToolbarItem::SidebarToggle => &icons::SIDEBAR,
        ToolbarItem::Back => &icons::BACK,
        ToolbarItem::Forward => &icons::FORWARD,
        ToolbarItem::Reload => &icons::RELOAD,
        ToolbarItem::NewTab => &icons::PLUS,
        ToolbarItem::Downloads => &icons::DOWNLOAD,
        ToolbarItem::Bookmarks => &icons::STAR,
        ToolbarItem::History => &icons::HISTORY,
        ToolbarItem::Settings => &icons::SETTINGS,
        ToolbarItem::Space => return None,
    })
}

/// A button as Customize Toolbar shows it, on a faint fill that marks it movable. A space shows
/// as an outline, filling its row in the sidebar.
fn customize_button(theme: &Theme, item: ToolbarItem, area: ToolbarArea, bar: Bar) -> El {
    let key = key(item, area);
    let button = match glyph(item) {
        Some(glyph) => {
            controls::icon_button_style(&key, item.label(), glyph, theme::ICON_BUTTON, theme)
        }
        None => {
            let space = el()
                .key(key)
                .h(theme::ICON_BUTTON)
                .min_w(theme::ICON_BUTTON)
                .radius(theme::ICON_BUTTON_RADIUS)
                .border(1.0, theme.control_border)
                .label(item.label())
                .help(item.label());
            if bar == Bar::Vertical {
                space.grow(1.0)
            } else {
                space.w(theme::ICON_BUTTON)
            }
        }
    };
    button.fill(theme.hover)
}

/// The accent line in the gap before a button, or after the last one.
fn drop_line(theme: &Theme, before: bool) -> El {
    let offset = -(theme::NAV_GAP + DROP_LINE) / 2.0;
    let (left, right) = if before {
        (Some(offset), None)
    } else {
        (None, Some(offset))
    };
    el().key(if before {
        "toolbar-drop-before"
    } else {
        "toolbar-drop-after"
    })
    .pin(left, Some(0.0), right, Some(0.0))
    .w(DROP_LINE)
    .radius(DROP_LINE / 2.0)
    .fill(theme.tab_drop_indicator)
    .inert()
    .a11y_hidden()
}

fn drags(source: El, dragged: Dragged) -> El {
    source
        .drag_payload(dragged)
        .on_payload_drag_start(move |state: &mut AppState, _, tx: &mut Tx| {
            if let Some(customizing) = &mut state.toolbar_customize {
                customizing.dragging = Some((dragged, None));
                tx.animated();
            }
        })
        .on_payload_drag_end(|state: &mut AppState, _, tx: &mut Tx| {
            if let Some(customizing) = &mut state.toolbar_customize {
                customizing.dragging = None;
                customizing.drop = None;
                tx.animated();
            }
        })
}

/// Makes `target` take dragged buttons into `area`, at the index `at` gives for the pointer.
fn takes_drops(
    target: El,
    area: ToolbarArea,
    at: impl Fn(&PointerEvent) -> usize + Copy + 'static,
) -> El {
    target
        .on_payload_hover(move |state: &mut AppState, hover: &PayloadHover, _| {
            follow(state, hover, |point| Some((area, at(point))));
        })
        .on_payload_drop_as(
            move |state: &mut AppState, &dragged: &Dragged, point, tx: &mut Tx| {
                state.place_toolbar_item(dragged.item, dragged.from, Some((area, at(&point))));
                tx.animated();
            },
        )
}

/// Tracks the pointer for the dragged button and the place a drop at it would take.
fn follow(
    state: &mut AppState,
    hover: &PayloadHover,
    drop: impl FnOnce(&PointerEvent) -> Option<(ToolbarArea, usize)>,
) {
    let Some(customizing) = &mut state.toolbar_customize else {
        return;
    };
    let point = hover.point();
    customizing.drop = point.as_ref().and_then(drop);
    if let (Some((_, pointer)), Some(point)) = (&mut customizing.dragging, point) {
        *pointer = Some([point.window_x, point.window_y]);
    }
}

/// Lets a dragged button follow the pointer over the whole window, `window` being its root.
pub(in crate::ui) fn track_drags(state: &AppState, window: El) -> El {
    if state.toolbar_customize.is_none() {
        return window;
    }
    window
        .accepts_payload(|_: &AppState, payload| payload.is::<Dragged>())
        .on_payload_hover(|state: &mut AppState, hover: &PayloadHover, _| {
            follow(state, hover, |_| None);
        })
}

/// The page area while customizing: every button as a tile to drag onto the toolbar, and the
/// place to drop one to take it off. The dragged button follows the pointer in `overlays`.
pub(in crate::ui) fn workbench(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) -> El {
    let customizing = state.toolbar_customize.as_ref();
    let dragging = customizing.and_then(|customizing| customizing.dragging);
    if let Some((dragged, Some([x, y]))) = dragging {
        overlays.push(ghost(theme, dragged.item, x, y));
    }
    let kit = theme.kit(theme.page);
    let actions = row()
        .gap(space::S2)
        .child(
            Button::new("Reset")
                .variant(ButtonVariant::Neutral)
                .on_press(|state: &mut AppState| state.reset_toolbar())
                .build(&kit),
        )
        .child(
            Button::new("Done")
                .variant(ButtonVariant::Submit)
                .on_press_tx(AppState::close_toolbar_customize)
                .build(&kit),
        );
    let heading = row()
        .w_full()
        .gap(space::S3)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(space::S1)
                .child(
                    text("Customize Toolbar")
                        .font(type_::TITLE)
                        .color(theme.text),
                )
                .child(
                    text("Drag a button onto the toolbar. Drag one back here to hide it.")
                        .font(type_::BODY)
                        .color(theme.text_muted)
                        .wrap(),
                ),
        )
        .child(actions);
    let mut groups = col().w_full().gap(space::S6);
    for (name, items) in GROUPS {
        let mut tiles = row().w_full().flex_wrap().gap(space::S2);
        for &item in items {
            tiles = tiles.child(tile(
                state,
                theme,
                item,
                dragging.map(|(dragged, _)| dragged),
            ));
        }
        groups = groups.child(
            col()
                .w_full()
                .gap(space::S2)
                .child(text(name).font(type_::LABEL).color(theme.text_muted))
                .child(tiles),
        );
    }
    let board = col()
        .key("toolbar-workbench")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .padding(space::S6)
        .gap(space::S6)
        .fill(theme.page)
        .radius(state.page_radius())
        .child(heading)
        .child(groups);
    board
        .on_payload_hover(|state: &mut AppState, hover: &PayloadHover, _| {
            follow(state, hover, |_| None);
        })
        .on_payload_drop_as(|state: &mut AppState, &dragged: &Dragged, _, tx: &mut Tx| {
            state.place_toolbar_item(dragged.item, dragged.from, None);
            tx.animated();
        })
}

/// A button on the workbench. One already on the toolbar dims, and still drags to move it. A
/// space never dims: each area can take one.
fn tile(state: &AppState, theme: &Theme, item: ToolbarItem, dragging: Option<Dragged>) -> El {
    let dragged = Dragged { item, from: None };
    let placed = !item.per_area() && state.settings.toolbar.contains(item);
    let mark = match glyph(item) {
        Some(glyph) => icon(glyph, theme::ICON).color(theme.icon),
        None => el()
            .size(theme::ICON * 1.75, theme::ICON * 0.75)
            .radius(theme::ICON_BUTTON_RADIUS / 2.0)
            .border(1.5, theme.icon),
    };
    let tile = col()
        .key(format!("toolbar-tile-{}", item.config_key()))
        .size(TILE, TILE * 0.8)
        .center()
        .gap(space::S2)
        .radius(theme::ICON_BUTTON_RADIUS * 1.5)
        .fill(theme.hover)
        .hover(theme.press)
        .border(1.0, theme.control_border)
        .label(item.label())
        .child(mark)
        .child(
            text(item.label())
                .font(type_::LABEL)
                .color(theme.text)
                .single_line(),
        )
        .opacity(if dragging == Some(dragged) {
            0.35
        } else if placed {
            0.5
        } else {
            1.0
        });
    drags(
        if placed {
            tile.help("On the toolbar. Drag to move it.")
        } else {
            tile.help("Drag onto the toolbar")
        },
        dragged,
    )
}

/// The button under the pointer while it drags. It sticks to the pointer, never springs after it.
fn ghost(theme: &Theme, item: ToolbarItem, x: f32, y: f32) -> El {
    let size = theme::ICON_BUTTON;
    let ghost = el()
        .key("toolbar-drag-ghost")
        .absolute(x - size / 2.0, y - size / 2.0)
        .size(size, size)
        .center()
        .radius(theme::ICON_BUTTON_RADIUS)
        .fill(theme.settings_surface)
        .border(1.0, theme.control_border)
        .shadow(4.0, 12.0, theme.overlay_shadow)
        .instant_changes()
        .inert()
        .a11y_hidden();
    match glyph(item) {
        Some(glyph) => ghost.child(icon(glyph, theme::ICON).color(theme.icon)),
        None => ghost.w(size * 2.0),
    }
}
