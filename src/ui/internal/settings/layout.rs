// SPDX-License-Identifier: GPL-3.0-only

//! Tabs & layout: where tabs, the sidebar and the address bar sit, pinned tabs, the page card and
//! Split View.

use elaris_ui::tok::type_;
use elaris_ui::{El, col, el, row, text};
use elaris_ui_kit::SegmentedControl;

use crate::app::AppState;
use crate::ui::components::menu::Dropdown;
use crate::ui::components::widgets::{setting, switch_kit};
use crate::ui::internal::PageContext;
use crate::ui::theme::{self, Theme};
use elaris_core::settings::{
    AddressBarPosition, NewTabPosition, PageStyle, PinnedClose, SidebarSide, SplitTabs, TabLayout,
};

use super::section;

/// Each choice takes an equal share of the control column.
const PAGE_STYLE_WIDTH: f32 = (theme::PAGE_CONTROL_WIDTH - PAGE_STYLE_GAP) / 2.0;
const PAGE_STYLE_HEIGHT: f32 = 50.0;
const PAGE_STYLE_GAP: f32 = elaris_ui::tok::space::S3;
const PAGE_STYLE_SIDEBAR: f32 = 22.0;
const PAGE_STYLE_LINE: f32 = 3.0;
const PAGE_STYLE_INSET: f32 = 4.0;
/// The widths of the three text lines in the sidebar sketch, shortening downwards.
const PAGE_STYLE_LINE_WIDTHS: [f32; 3] = [14.0, 12.0, 10.0];

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    vec![
        tabs(cx),
        pinned_tabs(cx),
        sidebar(cx),
        page(cx),
        split_view(cx),
    ]
}

/// Where tabs go, and the choices that only make sense for the chosen layout.
fn tabs(cx: &mut PageContext) -> El {
    let state = cx.state;
    let tab_layout = SegmentedControl::new(
        &TabLayout::ALL.map(TabLayout::label),
        TabLayout::ALL
            .iter()
            .position(|layout| *layout == state.settings.tab_layout),
    )
    .width(Some(theme::PAGE_CONTROL_WIDTH))
    .label("Tab Layout")
    .on_pick(|state: &mut AppState, index, tx| {
        state.set_tab_layout(TabLayout::ALL[index]);
        tx.animated();
        tx.motion(theme::SIDEBAR_TOGGLE);
    })
    .build(&cx.kit);
    let mut rows = vec![setting(
        cx,
        "Tab Layout",
        "Choose where open tabs appear.",
        tab_layout,
    )];
    if state.horizontal_tabs() {
        let compact_tabs = elaris_ui_kit::Switch::new(state.settings.compact_tabs)
            .standard()
            .label("Compact tabs")
            .hide_label()
            .on_toggle_tx(|state: &mut AppState, tx| {
                state.set_compact_tabs(!state.settings.compact_tabs);
                tx.animated();
                tx.motion(theme::SIDEBAR_TOGGLE);
            })
            .build(&switch_kit(&cx.kit));
        let pinned_tabs = SegmentedControl::new(
            &["Icons", "Full tabs"],
            Some(usize::from(state.settings.horizontal_full_pinned_tabs)),
        )
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("Pinned tabs")
        .on_pick(|state: &mut AppState, index, tx| {
            state.set_horizontal_full_pinned_tabs(index == 1);
            tx.animated();
            tx.motion(theme::SIDEBAR_TOGGLE);
        })
        .build(&cx.kit);
        let open_tab_on_startup = elaris_ui_kit::Switch::new(state.settings.open_tab_on_startup)
            .standard()
            .label("Open a new tab on startup")
            .hide_label()
            .on_toggle(|state: &mut AppState| {
                state.set_open_tab_on_startup(!state.settings.open_tab_on_startup)
            })
            .build(&switch_kit(&cx.kit));
        let show_tab_strip_when_empty =
            elaris_ui_kit::Switch::new(state.settings.show_tab_strip_when_empty)
                .standard()
                .label("Show tab row when empty")
                .hide_label()
                .on_toggle(|state: &mut AppState| {
                    state.set_show_tab_strip_when_empty(!state.settings.show_tab_strip_when_empty)
                })
                .build(&switch_kit(&cx.kit));
        let address_bar_width = SegmentedControl::new(
            &["Centered compact", "Full width"],
            Some(usize::from(
                state.settings.horizontal_address_bar_full_width,
            )),
        )
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("Empty window address bar")
        .on_pick(|state: &mut AppState, index, tx| {
            state.set_horizontal_address_bar_full_width(index == 1);
            tx.animated();
            tx.motion(theme::SIDEBAR_TOGGLE);
        })
        .build(&cx.kit);
        rows.extend([
            setting(
                cx,
                "Compact tabs",
                "Put the tabs, navigation and address bar in a single row.",
                compact_tabs,
            ),
            setting(
                cx,
                "Pinned tabs",
                "Show pinned tabs as icons, or as full tabs with their titles.",
                pinned_tabs,
            ),
            setting(
                cx,
                "Open a new tab on startup",
                "Start horizontal windows with a blank tab ready for an address.",
                open_tab_on_startup,
            ),
            setting(
                cx,
                "Show tab row when empty",
                "Keep the horizontal tab row visible when no tabs are open.",
                show_tab_strip_when_empty,
            ),
            setting(
                cx,
                "Empty window address bar",
                "Choose a centered compact field or one that fills the available width.",
                address_bar_width,
            ),
        ]);
    } else {
        let new_tab_position = SegmentedControl::new(
            &NewTabPosition::ALL.map(NewTabPosition::label),
            NewTabPosition::ALL
                .iter()
                .position(|position| *position == state.settings.new_tab_position),
        )
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("New Tab Button")
        .on_pick(|state: &mut AppState, index, tx| {
            state.set_new_tab_position(NewTabPosition::ALL[index]);
            tx.animated();
            tx.motion(theme::TAB_REORDER_MOTION);
        })
        .build(&cx.kit);
        rows.push(setting(
            cx,
            "New Tab button",
            "Choose whether New Tab sits above or below the tabs in the vertical sidebar.",
            new_tab_position,
        ));
    }
    section("Tabs", cx.theme, rows)
}

/// What favourites and pinned tabs do on close, on launch, and when the address bar leaves their site.
fn pinned_tabs(cx: &mut PageContext) -> El {
    let settings = &cx.state.settings;
    let close = Dropdown::new("settings-pinned-close", "When closing a pinned tab")
        .options(PinnedClose::ALL.map(|option| (option, option.label())))
        .current(settings.pinned_close)
        .open(cx.state.pinned_close_picker_open)
        .on_toggle(|state, _| state.pinned_close_picker_open = !state.pinned_close_picker_open)
        .on_close(|state| state.pinned_close_picker_open = false)
        .on_choose(|state, behaviour| {
            state.set_pinned_close(behaviour);
            state.pinned_close_picker_open = false;
        })
        .build(cx.state, cx.theme, cx.overlays);
    let restore_home = elaris_ui_kit::Switch::new(settings.pinned_restore_home)
        .standard()
        .label("Open pinned pages on launch")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_pinned_restore_home(!state.settings.pinned_restore_home);
        })
        .build(&switch_kit(&cx.kit));
    let other_sites = elaris_ui_kit::Switch::new(settings.pinned_other_sites_in_new_tab)
        .standard()
        .label("Open other sites in a new tab")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_pinned_other_sites_in_new_tab(!state.settings.pinned_other_sites_in_new_tab);
        })
        .build(&switch_kit(&cx.kit));
    section(
        "Pinned tabs",
        cx.theme,
        [
            setting(
                cx,
                "When closing a pinned tab",
                "Unless set to close the tab, favourites and pinned tabs stay in the sidebar. Resetting goes back to the page you pinned, with fresh history.",
                close,
            ),
            setting(
                cx,
                "Open pinned pages on launch",
                "Restore favourites and pinned tabs on the page you pinned instead of the last one you saw.",
                restore_home,
            ),
            setting(
                cx,
                "Open other sites in a new tab",
                "An address for another site, typed into a favourite or pinned tab, opens in a new tab.",
                other_sites,
            ),
        ],
    )
}

/// The sidebar's side and, for vertical tabs, where the address bar lives.
fn sidebar(cx: &mut PageContext) -> El {
    let state = cx.state;
    let sidebar_side = SegmentedControl::new(
        &SidebarSide::ALL.map(SidebarSide::label),
        SidebarSide::ALL
            .iter()
            .position(|side| *side == state.settings.sidebar_side),
    )
    .width(Some(theme::PAGE_CONTROL_WIDTH))
    .label("Sidebar Position")
    .on_pick(|state: &mut AppState, index, tx| {
        state.set_sidebar_side(SidebarSide::ALL[index]);
        tx.animated();
        tx.motion(theme::SIDEBAR_TOGGLE);
    })
    .build(&cx.kit);
    let mut rows = vec![setting(
        cx,
        "Sidebar position",
        "Choose which side of the window the vertical sidebar sits on.",
        sidebar_side,
    )];
    if !state.horizontal_tabs() {
        let address_bar = SegmentedControl::new(
            &AddressBarPosition::ALL.map(AddressBarPosition::label),
            AddressBarPosition::ALL
                .iter()
                .position(|position| *position == state.settings.address_bar),
        )
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("Address Bar")
        .on_pick(|state: &mut AppState, index, tx| {
            state.set_address_bar(AddressBarPosition::ALL[index]);
            tx.animated();
            tx.motion(theme::SIDEBAR_TOGGLE);
        })
        .build(&cx.kit);
        rows.push(setting(
            cx,
            "Address bar",
            "Choose whether the address bar sits in the sidebar or in a toolbar above the page.",
            address_bar,
        ));
        if state.settings.address_bar == AddressBarPosition::Sidebar {
            let collapsed_toolbar = SegmentedControl::new(
                &["Keep toolbar", "Fill window"],
                Some(usize::from(!state.settings.collapsed_toolbar)),
            )
            .width(Some(theme::PAGE_CONTROL_WIDTH))
            .label("When the sidebar is hidden")
            .on_pick(|state: &mut AppState, index, tx| {
                state.set_collapsed_toolbar(index == 0);
                tx.animated();
                tx.motion(theme::SIDEBAR_TOGGLE);
            })
            .build(&cx.kit);
            // Indented: it only refines the Sidebar choice above.
            rows.push(
                setting(
                    cx,
                    "When the sidebar is hidden",
                    "Keep a toolbar with the address bar above the page, or let the page fill the window.",
                    collapsed_toolbar,
                )
                .pl(theme::PAGE_ROW_GAP),
            );
        }
    }
    section("Sidebar", cx.theme, rows)
}

fn page(cx: &mut PageContext) -> El {
    let control = page_style_control(cx.state.settings.page_style, cx.theme);
    section(
        "Page",
        cx.theme,
        [setting(
            cx,
            "The page as a card",
            "A little room around the page, with rounded corners.",
            control,
        )],
    )
}

fn split_view(cx: &mut PageContext) -> El {
    const OPTIONS: [usize; 3] = [2, 3, 4];
    let selected = OPTIONS
        .iter()
        .position(|limit| *limit == cx.state.settings.split_view_limit);
    let control = SegmentedControl::new(&["2", "3", "4"], selected)
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("Maximum split panes")
        .on_pick(|state: &mut AppState, index, _| state.set_split_view_limit(OPTIONS[index]))
        .build(&cx.kit);
    let tabs = SegmentedControl::new(
        &SplitTabs::ALL.map(SplitTabs::label),
        SplitTabs::ALL
            .iter()
            .position(|tabs| *tabs == cx.state.settings.split_tabs),
    )
    .label("Split tabs")
    .on_pick(|state: &mut AppState, index, _| state.set_split_tabs(SplitTabs::ALL[index]))
    .build(&cx.kit);
    let markers = elaris_ui_kit::Switch::new(cx.state.settings.split_tab_markers)
        .standard()
        .label("Show split-tab markers")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_split_tab_markers(!state.settings.split_tab_markers);
        })
        .build(&switch_kit(&cx.kit));
    section(
        "Split View",
        cx.theme,
        [
            setting(
                cx,
                "Maximum panes",
                "Choose how many pages can appear in the split view grid. Higher limits are available in config.toml.",
                control,
            ),
            setting(
                cx,
                "Split tabs",
                "Auto folds a split to icons when its tabs get narrow. Collapsed keeps only the focused tab's title. Compact shows one chip.",
                tabs,
            ),
            setting(
                cx,
                "Show split-tab markers",
                "Mark split tabs that sit outside a joined row in the sidebar.",
                markers,
            ),
        ],
    )
}

/// Two small window sketches, sidebar beside page, one per [`PageStyle`].
fn page_style_control(selected: PageStyle, theme: &Theme) -> El {
    let mut choices = row()
        .key("page-style-options")
        .role("radiogroup")
        .label("Page style")
        .w(theme::PAGE_CONTROL_WIDTH)
        .gap(PAGE_STYLE_GAP);
    for (index, style) in PageStyle::ALL.into_iter().enumerate() {
        let is_selected = selected == style;
        let card = style == PageStyle::Card;
        let mut lines = col()
            .key("sidebar")
            .w(PAGE_STYLE_SIDEBAR)
            .h_full()
            .padding(PAGE_STYLE_INSET + 2.0)
            .gap(PAGE_STYLE_LINE);
        for width in PAGE_STYLE_LINE_WIDTHS {
            lines = lines.child(
                el().w(width)
                    .h(PAGE_STYLE_LINE)
                    .radius(PAGE_STYLE_LINE / 2.0)
                    .fill(theme.text_muted),
            );
        }
        let mut page = el().key("page").grow(1.0).h_full().fill(theme.page);
        if card {
            // Concentric with the sketch's corners, one inset in.
            page = page.radius(elaris_ui::tok::radius::MD - PAGE_STYLE_INSET);
        }
        // Edge to edge, only a hairline parts the sidebar from the page.
        let divider = (!card).then(|| {
            el().key("divider")
                .w(1.0)
                .h_full()
                .fill(theme.control_border)
        });
        let sketch = row()
            .key("sketch")
            .size(PAGE_STYLE_WIDTH, PAGE_STYLE_HEIGHT)
            .padding(if card { PAGE_STYLE_INSET } else { 0.0 })
            .pl(0.0)
            .radius(elaris_ui::tok::radius::MD)
            .clip_rounded(elaris_ui::tok::radius::MD)
            .border(
                if is_selected { 2.0 } else { 1.0 },
                if is_selected {
                    theme.accent
                } else {
                    theme.control_border
                },
            )
            .a11y_hidden()
            .child(lines)
            .children(divider)
            .child(page);
        choices = choices.child(
            col()
                .key(format!("page-style-{}", style.config_key()))
                .w(PAGE_STYLE_WIDTH)
                .role("radio")
                .label(style.label())
                .checked(is_selected)
                .position_in_set(index + 1, PageStyle::ALL.len())
                .gap(elaris_ui::tok::space::S1)
                .items_center()
                .radius(elaris_ui::tok::radius::MD)
                .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
                .on_press_tx(move |state: &mut AppState, tx| {
                    state.set_page_style(style);
                    tx.animated();
                })
                .child(sketch)
                .child(
                    text(style.label())
                        .font(type_::LABEL)
                        .color(if is_selected {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .a11y_hidden(),
                ),
        );
    }
    choices
}
