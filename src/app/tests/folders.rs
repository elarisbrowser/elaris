// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::tab::TabSection;
use elaris_ui::TextEdit;

fn four_tabs() -> (AppState, [TabId; 4]) {
    let mut state = AppState::new(Some("one.example"));
    let first = state.browser.active_tab().unwrap().id();
    let rest = ["two.example", "three.example", "four.example"]
        .map(|url| state.browser.open_tab(url).unwrap());
    (state, [first, rest[0], rest[1], rest[2]])
}

#[test]
fn a_new_folder_opens_its_name_field_and_takes_the_typed_name() {
    let (mut state, tabs) = four_tabs();
    state.new_folder_with_tab(tabs[1], &mut Tx::default());
    let folder = state.renaming_folder.expect("the name field opens");
    assert_eq!(state.browser.tab(tabs[1]).unwrap().folder(), Some(folder));
    let name = &state.folder_name_input;
    assert_eq!((name.anchor, name.focus), (0, name.text.len()));
    state.folder_name_input = TextEdit::new("Work".to_string());
    state.commit_folder_rename();
    assert_eq!(state.browser.folder(folder).unwrap().name, "Work");
    assert_eq!(state.renaming_folder, None);
}

#[test]
fn a_collapsed_folder_hides_all_but_the_active_tab() {
    let (mut state, tabs) = four_tabs();
    let folder = state.browser.create_folder(&tabs[1..3], "Work").unwrap();
    state.browser.activate_tab(tabs[1]);
    assert!(state.tabs_hidden_by_folders(TabSection::Regular).is_empty());
    state.toggle_folder(folder);
    assert_eq!(state.tabs_hidden_by_folders(TabSection::Regular), [tabs[2]]);
    state.browser.activate_tab(tabs[3]);
    assert_eq!(
        state.tabs_hidden_by_folders(TabSection::Regular),
        [tabs[1], tabs[2]]
    );
}

#[test]
fn a_collapsed_folder_keeps_the_active_split_together() {
    let (mut state, tabs) = four_tabs();
    state.browser.create_folder(&tabs[1..4], "Work").unwrap();
    state.browser.activate_tab(tabs[1]);
    state.browser.place_split(tabs[1], 0);
    state.browser.place_split(tabs[2], 1);
    let folder = state.browser.tab(tabs[1]).unwrap().folder().unwrap();
    state.toggle_folder(folder);
    assert_eq!(state.tabs_hidden_by_folders(TabSection::Regular), [tabs[3]]);
}

#[test]
fn the_folder_menu_belongs_to_its_folder_until_another_menu_opens() {
    let (mut state, tabs) = four_tabs();
    let folder = state.browser.create_folder(&tabs[1..3], "Work").unwrap();
    let point = elaris_ui::PointerPress { x: 100.0, y: 100.0 };
    state.open_folder_menu(folder, point);
    assert_eq!(state.context_folder(), Some(folder));
    state.open_context_menu(Some(tabs[1]), point);
    assert_eq!(state.context_folder(), None);
    state.open_folder_menu(folder, point);
    state.dismiss_context_menu();
    assert_eq!(state.context_folder(), None);
}

#[test]
fn moving_tabs_in_and_out_and_ungrouping_keep_every_tab() {
    let (mut state, tabs) = four_tabs();
    let folder = state.browser.create_folder(&tabs[1..2], "Work").unwrap();
    state.move_tab_into_folder(tabs[3], folder);
    let order = |state: &AppState| -> Vec<(TabId, bool)> {
        state
            .browser
            .section_tabs(TabSection::Regular)
            .map(|tab| (tab.id(), tab.folder().is_some()))
            .collect()
    };
    assert_eq!(
        order(&state),
        [
            (tabs[0], false),
            (tabs[1], true),
            (tabs[3], true),
            (tabs[2], false)
        ]
    );
    state.move_tab_out_of_folder(tabs[1]);
    assert_eq!(
        order(&state),
        [
            (tabs[0], false),
            (tabs[3], true),
            (tabs[1], false),
            (tabs[2], false)
        ]
    );
    state.new_folder_with_tab(tabs[0], &mut Tx::default());
    let renaming = state.renaming_folder.unwrap();
    state.ungroup_folder(renaming);
    assert_eq!(state.renaming_folder, None);
    state.ungroup_folder(folder);
    assert_eq!(
        order(&state),
        [
            (tabs[0], false),
            (tabs[3], false),
            (tabs[1], false),
            (tabs[2], false)
        ]
    );
}

#[test]
fn typing_a_name_in_the_sidebar_and_pressing_enter_renames_the_folder() {
    use elaris_ui::{Env, Ime, Key, KeyEvent, Mods, Runtime};

    let (mut state, tabs) = four_tabs();
    let folder = state.browser.create_folder(&tabs[1..3], "Folder").unwrap();
    let mut runtime = Runtime::new(
        state,
        crate::ui::view,
        (1040.0, 640.0),
        Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    runtime.update(|state, tx| state.start_folder_rename(folder, tx));
    runtime.frame(0.016);
    let key = crate::app::folders::rename_key(folder);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some(key.as_str())),
        "the name field takes focus"
    );
    runtime.ime(Ime::Commit("Work".into()));
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.frame(0.032);
    assert_eq!(runtime.state.renaming_folder, None);
    assert_eq!(runtime.state.browser.folder(folder).unwrap().name, "Work");
}

fn section_ids(state: &AppState, section: TabSection) -> Vec<TabId> {
    state.browser.section_tabs(section).map(Tab::id).collect()
}

#[test]
fn taking_a_split_out_of_its_folder_keeps_its_pane_order() {
    let (mut state, tabs) = four_tabs();
    let folder = state.browser.create_folder(&tabs[1..], "Work").unwrap();
    state.browser.activate_tab(tabs[1]);
    state.browser.place_split(tabs[2], 1);
    state.move_tab_out_of_folder(tabs[2]);
    assert_eq!(
        section_ids(&state, TabSection::Regular),
        [tabs[0], tabs[3], tabs[1], tabs[2]]
    );
    assert_eq!(state.browser.folder_tabs(folder).count(), 1);
    assert_eq!(state.browser.split_members(tabs[2]), [tabs[1], tabs[2]]);
    assert_eq!(state.browser.visible_tabs(), [Some(tabs[1]), Some(tabs[2])]);

    // Back in, the split lands at the folder's end in pane order.
    state.move_tab_into_folder(tabs[1], folder);
    assert_eq!(
        section_ids(&state, TabSection::Regular),
        [tabs[0], tabs[3], tabs[1], tabs[2]]
    );
    assert_eq!(state.browser.folder_tabs(folder).count(), 3);
}

/// Four tabs with an a|b|c split of the last three.
fn three_pane_split() -> (AppState, [TabId; 4]) {
    let (mut state, tabs) = four_tabs();
    state.browser.split_view_limit = 3;
    state.browser.activate_tab(tabs[1]);
    state.browser.place_split(tabs[2], 1);
    assert!(state.browser.add_split_pane());
    state.browser.place_split(tabs[3], 2);
    assert_eq!(state.browser.split_members(tabs[1]), tabs[1..]);
    (state, tabs)
}

#[test]
fn a_split_scattered_across_folders_moves_sections_one_tab_at_a_time() {
    // a and b share a folder, c sits outside it: the sidebar shows no joined row, so pinning a
    // takes a alone.
    let (mut state, tabs) = three_pane_split();
    let folder = state.browser.create_folder(&tabs[1..3], "Work").unwrap();
    state
        .commit_tab_move_group(&[tabs[1]], TabSection::Pinned, 0, None)
        .unwrap();
    assert_eq!(section_ids(&state, TabSection::Pinned), [tabs[1]]);
    assert_eq!(
        section_ids(&state, TabSection::Regular),
        [tabs[0], tabs[2], tabs[3]]
    );
    assert_eq!(state.browser.folder_tabs(folder).count(), 1);
    assert_eq!(state.browser.split_members(tabs[1]), tabs[1..]);

    let (mut state, tabs) = three_pane_split();
    state.browser.create_folder(&tabs[1..3], "Work").unwrap();
    state.move_tab_to_section_animated(tabs[2], TabSection::Pinned, &mut Tx::default());
    assert_eq!(section_ids(&state, TabSection::Pinned), [tabs[2]]);

    // With no folders, partners in the same section still travel, as before folders.
    let (mut state, tabs) = three_pane_split();
    state
        .browser
        .move_tab_to(tabs[3], TabSection::Pinned, 0)
        .unwrap();
    state.move_tab_to_section_animated(tabs[1], TabSection::Pinned, &mut Tx::default());
    assert_eq!(
        section_ids(&state, TabSection::Pinned),
        [tabs[3], tabs[1], tabs[2]]
    );
    assert_eq!(state.browser.split_members(tabs[1]), tabs[1..]);
}
