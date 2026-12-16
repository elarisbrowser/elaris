// SPDX-License-Identifier: GPL-3.0-only

//! The New Tab button's choice of profile, and where a tab of another profile goes.

use super::*;
use elaris_core::context::ProfileId;
use elaris_core::profiles::{ProfileInfo, ProfileState};
use elaris_ui::{Env, PointerPress, Runtime};

fn info(id: ProfileId, name: &str) -> ProfileInfo {
    ProfileInfo {
        id,
        name: name.into(),
        state: ProfileState::Active,
        color: None,
        icon: None,
    }
}

/// A window whose home space browses with the default profile, with "Work" open beside it.
fn window() -> (Runtime<AppState>, ProfileId) {
    let mut state = AppState::new(Some("elaris://newtab"));
    state.settings.glass_enabled = false;
    let work = crate::profiles::other_profile_id();
    state.browser.add_profile(work, None);
    state.profile_directory = vec![info(ProfileId::DEFAULT, "Personal"), info(work, "Work")];
    let runtime = Runtime::new(
        state,
        crate::ui::view,
        (1280.0, 800.0),
        Env::new(false, 1.0),
    );
    (runtime, work)
}

fn centre(
    runtime: &mut Runtime<AppState>,
    find: impl Fn(&elaris_ui::ElementInfo) -> bool,
) -> (f32, f32) {
    runtime.frame(0.0);
    let element = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && find(element))
        .expect("the element is rendered");
    let [x, y, w, h] = element.rect;
    (x + w / 2.0, y + h / 2.0)
}

fn press_new_tab_button(runtime: &mut Runtime<AppState>) {
    let (x, y) = centre(runtime, |element| element.key.as_deref() == Some("new-tab"));
    runtime.pointer_down(x, y);
    runtime.frame(0.0);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
}

fn active_owner(state: &AppState) -> (elaris_session::spaces::SpaceId, ProfileId) {
    let tab = state.browser.active_tab().expect("a tab is active");
    (tab.space(), tab.profile())
}

#[test]
fn the_new_tab_menu_opens_a_tab_in_the_chosen_profile_in_this_space() {
    let (mut runtime, work) = window();
    let (x, y) = centre(&mut runtime, |element| {
        element.key.as_deref() == Some("new-tab")
    });
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    runtime.frame(0.016);
    runtime.frame(0.5);
    assert!(runtime.state.new_tab_menu_open());
    let tabs = runtime.state.browser.tabs().len();
    let (x, y) = centre(&mut runtime, |element| {
        element.label.as_deref() == Some("New Tab in Work")
    });
    runtime.pointer_down(x, y);
    runtime.frame(0.0);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);

    let state = &runtime.state;
    let home = state.browser.active_space();
    assert_eq!(state.browser.tabs().len(), tabs + 1);
    assert_eq!(active_owner(state), (home, work));
    assert_eq!(state.browser.space_profile(home), ProfileId::DEFAULT);
    assert!(!state.new_tab_menu_open());
}

#[test]
fn asking_for_a_profile_turns_a_click_on_new_tab_into_the_menu() {
    let (mut runtime, _) = window();
    let tabs = runtime.state.browser.tabs().len();
    press_new_tab_button(&mut runtime);
    assert_eq!(runtime.state.browser.tabs().len(), tabs + 1);
    assert_eq!(
        active_owner(&runtime.state).1,
        ProfileId::DEFAULT,
        "a plain click opens the tab in the space's profile",
    );

    runtime.update(|state, _| state.set_ask_new_tab_profile(true));
    press_new_tab_button(&mut runtime);
    assert!(runtime.state.new_tab_menu_open());
    assert_eq!(runtime.state.browser.tabs().len(), tabs + 1);

    // The shortcut never asks.
    runtime.update(|state, tx| {
        state.dismiss_context_menu();
        crate::app::new_tab(state, tx);
    });
    assert_eq!(runtime.state.browser.tabs().len(), tabs + 2);
    assert_eq!(active_owner(&runtime.state).1, ProfileId::DEFAULT);
}

#[test]
fn a_tab_of_another_profile_goes_to_that_profiles_space_only_when_set() {
    let (mut runtime, work) = window();
    let home = runtime.state.browser.active_space();
    let office = runtime
        .state
        .browser
        .create_space("Office", None, None, work)
        .unwrap();

    runtime.update(|state, tx| state.new_tab_in_profile(work, tx));
    assert_eq!(active_owner(&runtime.state), (home, work));

    runtime.update(|state, tx| {
        state.set_profile_tabs_in_own_space(true);
        state.new_tab_in_profile(work, tx);
    });
    assert_eq!(runtime.state.browser.active_space(), office);
    assert_eq!(active_owner(&runtime.state), (office, work));

    // A profile with no space of its own keeps the tab where it was asked for.
    runtime.update(|state, tx| state.new_tab_in_profile(ProfileId::DEFAULT, tx));
    assert_eq!(runtime.state.browser.active_space(), home);
    runtime.update(|state, tx| {
        state.browser.set_space_profile(home, work);
        state.new_tab_in_profile(ProfileId::DEFAULT, tx);
    });
    assert_eq!(active_owner(&runtime.state).1, ProfileId::DEFAULT);
}

#[test]
fn a_window_with_one_profile_keeps_the_sidebar_menu_on_new_tab() {
    let (mut runtime, _) = window();
    runtime.state.profile_directory.truncate(1);
    runtime.update(|state, tx| {
        crate::app::open_new_tab_menu(state, PointerPress { x: 40.0, y: 200.0 }, tx);
    });
    assert!(runtime.state.context_menu().is_some());
    assert!(!runtime.state.new_tab_menu_open());
}

#[test]
fn only_a_tab_of_another_profile_than_its_space_shows_its_owner_badge() {
    use crate::tab::TabSection;
    let (mut runtime, work) = window();
    let browser = &mut runtime.state.browser;
    let space = browser.active_space();
    let own = browser
        .restore_tab_into(
            "https://own.example/",
            "Own",
            true,
            TabSection::Regular,
            space,
            ProfileId::DEFAULT,
        )
        .unwrap();
    let foreign = browser
        .restore_tab_into(
            "https://work.example/",
            "Work page",
            true,
            TabSection::Regular,
            space,
            work,
        )
        .unwrap();
    let favourite = browser
        .restore_tab_into(
            "https://saved.example/",
            "Saved",
            true,
            TabSection::Favourite,
            space,
            work,
        )
        .unwrap();
    runtime.frame(0.0);
    let elements = runtime.elements();
    let badged = |id: crate::tab::TabId| {
        let key = format!("tab-profile-{}", id.raw());
        elements
            .iter()
            .any(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))
    };
    assert!(badged(foreign));
    assert!(!badged(own));
    assert!(!badged(favourite));
    let label = |id: crate::tab::TabId| {
        let key = format!("tab-{}", id.raw());
        elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .and_then(|element| element.label.clone())
    };
    assert_eq!(label(foreign).as_deref(), Some("Work page, Work profile"));
    assert_eq!(label(own).as_deref(), Some("Own"));
}

/// Reopening a closed tab, or duplicating one, keeps the profile it browsed with, even in a
/// space of another.
#[test]
fn a_reopened_or_duplicated_tab_keeps_its_profile() {
    use crate::tab::TabSection;
    let (mut runtime, work) = window();
    let state = &mut runtime.state;
    let space = state.browser.active_space();
    let foreign = state
        .browser
        .restore_tab_into(
            "https://work.example/",
            "Work page",
            false,
            TabSection::Regular,
            space,
            work,
        )
        .unwrap();
    state.duplicate(foreign);
    assert_eq!(active_owner(state), (space, work));

    state.close(foreign);
    let reopened = state.reopen_recently_closed(0).expect("the tab reopens");
    assert_eq!(state.browser.tab(reopened).unwrap().profile(), work);
    assert_eq!(state.browser.tab(reopened).unwrap().space(), space);
}
