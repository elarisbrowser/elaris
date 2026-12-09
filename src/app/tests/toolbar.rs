// SPDX-License-Identifier: GPL-3.0-only

use elaris_ui::{Env, Runtime};

use super::*;
use elaris_core::settings::{TabLayout, Toolbar, ToolbarArea, ToolbarItem};

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut runtime = Runtime::new(state, crate::ui::view, (960.0, 640.0), Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime.frame(1.0);
    runtime
}

fn rect(runtime: &Runtime<AppState>, key: &str) -> Option<[f32; 4]> {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .map(|element| element.rect)
}

fn center(runtime: &Runtime<AppState>, key: &str) -> [f32; 2] {
    let [x, y, w, h] = rect(runtime, key).unwrap_or_else(|| panic!("{key} is drawn"));
    [x + w / 2.0, y + h / 2.0]
}

fn drag(runtime: &mut Runtime<AppState>, from: [f32; 2], to: [f32; 2]) {
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    runtime.pointer_move(from[0] + 20.0, from[1] + 20.0);
    runtime.frame(1.1);
    runtime.pointer_move(to[0], to[1]);
    runtime.frame(1.2);
    runtime.pointer_up(to[0], to[1]);
    runtime.frame(1.3);
    runtime.frame(2.0);
}

#[test]
fn the_sidebar_shows_each_area_in_the_order_the_settings_keep() {
    let mut runtime = runtime(AppState::new(Some("one.example")));
    let x = |runtime: &Runtime<AppState>, key| rect(runtime, key).map(|r| r[0]);
    assert!(x(&runtime, "back").unwrap() < x(&runtime, "reload").unwrap());
    // The end area is the sidebar's bottom row.
    let back = rect(&runtime, "back").unwrap();
    let settings = rect(&runtime, "sidebar-settings").unwrap();
    assert!(settings[1] > back[1] + 100.0);

    runtime.update(|state, _| {
        state.settings.toolbar = Toolbar {
            start: vec![ToolbarItem::Reload, ToolbarItem::Back],
            end: vec![ToolbarItem::Settings, ToolbarItem::History],
        }
    });
    runtime.frame(2.0);
    assert!(x(&runtime, "forward").is_none());
    assert!(x(&runtime, "downloads-button").is_none());
    assert!(x(&runtime, "reload").unwrap() < x(&runtime, "back").unwrap());
    assert!(x(&runtime, "sidebar-settings").unwrap() < x(&runtime, "toolbar-history").unwrap());
}

#[test]
fn each_sidebar_row_spaces_its_buttons_and_takes_the_sidebar_toggle() {
    let mut runtime = runtime(AppState::new(Some("one.example")));
    let rect = |runtime: &Runtime<AppState>, key| {
        rect(runtime, key).unwrap_or_else(|| panic!("{key} is drawn"))
    };
    // By default the toggle leads the top row and its space pushes navigation to the far end.
    let toggle = rect(&runtime, "toggle-sidebar");
    let back = rect(&runtime, "back");
    assert_eq!(toggle[1], back[1]);
    assert!(back[0] - toggle[0] > 100.0);

    runtime.update(|state, _| {
        state.settings.toolbar = Toolbar {
            start: vec![ToolbarItem::Back, ToolbarItem::Forward],
            end: vec![
                ToolbarItem::Settings,
                ToolbarItem::Space,
                ToolbarItem::History,
                ToolbarItem::SidebarToggle,
            ],
        }
    });
    runtime.frame(2.0);
    // The toggle moved to the bottom row's far end, past the space.
    let settings = rect(&runtime, "sidebar-settings");
    let toggle = rect(&runtime, "toggle-sidebar");
    assert_eq!(toggle[1], settings[1]);
    assert!(rect(&runtime, "toolbar-history")[0] - settings[0] > 100.0);
    assert!(toggle[0] > rect(&runtime, "toolbar-history")[0]);

    // Hidden, the sidebar still leaves its toggle atop the window, beside Back.
    runtime.update(|state, tx| crate::ui::toggle_sidebar(state, tx));
    runtime.frame(3.0);
    runtime.frame(4.0);
    assert!(runtime.state.sidebar.collapsed);
    let top = rect(&runtime, "back")[1];
    assert!(runtime.elements().into_iter().any(|element| {
        element.key.as_deref() == Some("toggle-sidebar") && element.rect[1] == top
    }));
}

#[test]
fn a_horizontal_toolbar_puts_its_end_area_after_the_address_bar() {
    let mut state = AppState::new(Some("one.example"));
    state.set_tab_layout(TabLayout::Horizontal);
    let runtime = runtime(state);
    let x = |key| rect(&runtime, key).unwrap_or_else(|| panic!("{key} is drawn"))[0];
    let address = x("horizontal-address-bar");
    assert!(x("back") < address);
    assert!(x("downloads-button") > address);
    assert!(x("bookmarks-button") < x("sidebar-settings"));
    // Only the sidebar's rows have room for a space, or a sidebar to toggle.
    assert!(rect(&runtime, "toolbar-space-start").is_none());
    assert!(rect(&runtime, "toggle-sidebar").is_none());
}

#[test]
fn customize_toolbar_drags_buttons_on_and_off_the_toolbar() {
    let mut runtime = runtime(AppState::new(Some("one.example")));
    runtime.update(|state, tx| state.open_toolbar_customize(tx));
    runtime.frame(1.0);
    assert!(rect(&runtime, "toolbar-workbench").is_some());

    // Onto the left half of Back: History goes in before it.
    let tile = center(&runtime, "toolbar-tile-history");
    let [x, y, _, h] = rect(&runtime, "toolbar-back").unwrap();
    drag(&mut runtime, tile, [x + 2.0, y + h / 2.0]);
    assert_eq!(
        runtime.state.settings.toolbar.area(ToolbarArea::Start),
        [
            ToolbarItem::SidebarToggle,
            ToolbarItem::Space,
            ToolbarItem::History,
            ToolbarItem::Back,
            ToolbarItem::Forward,
            ToolbarItem::Reload
        ]
    );

    // Back onto the workbench takes it off.
    let button = center(&runtime, "toolbar-history");
    let tile = center(&runtime, "toolbar-tile-new_tab");
    drag(&mut runtime, button, tile);
    assert!(
        !runtime
            .state
            .settings
            .toolbar
            .contains(ToolbarItem::History)
    );

    runtime.update(|state, tx| state.close_toolbar_customize(tx));
    runtime.frame(3.0);
    assert!(rect(&runtime, "toolbar-workbench").is_none());
    assert!(rect(&runtime, "toolbar-history").is_none());
}

#[test]
fn the_drag_ghost_sticks_to_the_pointer() {
    let mut runtime = runtime(AppState::new(Some("one.example")));
    runtime.update(|state, tx| state.open_toolbar_customize(tx));
    runtime.frame(1.0);

    let [x, y] = center(&runtime, "toolbar-tile-history");
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 20.0, y + 20.0);
    runtime.frame(1.1);
    // One frame after a long jump, the ghost is already under the pointer.
    runtime.pointer_move(x - 300.0, y - 200.0);
    runtime.frame(1.116);
    let [gx, gy] = center(&runtime, "toolbar-drag-ghost");
    assert!((gx - (x - 300.0)).abs() < 1.0 && (gy - (y - 200.0)).abs() < 1.0);
    runtime.pointer_up(x - 300.0, y - 200.0);
}
