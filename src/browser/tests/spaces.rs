// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::tab::TabSection;
use elaris_core::context::ProfileId;

fn urls(browser: &Browser) -> Vec<String> {
    browser
        .shown_tabs()
        .iter()
        .map(|tab| tab.url.clone())
        .collect()
}

fn two_spaces() -> (Browser, elaris_session::spaces::SpaceId) {
    let mut browser = Browser::default();
    let work = browser
        .create_space("Work", None, None, elaris_core::context::ProfileId::DEFAULT)
        .unwrap();
    (browser, work)
}

#[test]
fn each_space_shows_only_its_own_tabs() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    browser.open_tab("https://work.example/").unwrap();
    assert_eq!(urls(&browser), ["https://work.example/"]);
    assert_eq!(browser.tabs().len(), 2);
    browser.focus_space(browser.spaces().first());
    assert_eq!(urls(&browser), ["https://home.example/"]);
}

#[test]
fn a_space_remembers_the_tab_it_showed() {
    let (mut browser, work) = two_spaces();
    let first = browser.open_tab("https://a.example/").unwrap();
    let second = browser.open_tab("https://b.example/").unwrap();
    browser.activate_tab(second);
    browser.focus_space(work);
    assert!(browser.active_tab().is_none());
    browser.focus_space(browser.spaces().first());
    assert_eq!(browser.active_tab().map(Tab::id), Some(second));
    assert_ne!(Some(first), browser.active_tab().map(Tab::id));
}

#[test]
fn favourites_are_shared_by_every_space() {
    let (mut browser, work) = two_spaces();
    let tab = browser.open_tab("https://fav.example/").unwrap();
    browser.move_tab_to(tab, TabSection::Favourite, 0).unwrap();
    browser.focus_space(work);
    assert_eq!(urls(&browser), ["https://fav.example/"]);
}

#[test]
fn closing_the_last_tab_of_a_space_shows_the_blank_page_not_another_space() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    let only = browser.open_tab("https://work.example/").unwrap();
    browser.close_tab(only);
    assert!(browser.active_tab().is_none());
    assert_eq!(browser.active_space(), work);
}

#[test]
fn activating_a_tab_of_another_space_brings_its_space_forward() {
    let (mut browser, work) = two_spaces();
    let home = browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    browser.activate_tab(home);
    assert_eq!(browser.active_space(), browser.spaces().first());
    assert_eq!(browser.active_tab().map(Tab::id), Some(home));
}

#[test]
fn tab_cycling_stays_in_the_space() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    let a = browser.open_tab("https://a.example/").unwrap();
    let b = browser.open_tab("https://b.example/").unwrap();
    assert_eq!(browser.tab_beside(a, 1), Some(b));
    assert_eq!(browser.tab_beside(b, 1), Some(a));
}

#[test]
fn moving_a_tab_to_another_space_leaves_its_old_one() {
    let (mut browser, work) = two_spaces();
    let a = browser.open_tab("https://a.example/").unwrap();
    let b = browser.open_tab("https://b.example/").unwrap();
    browser.activate_tab(a);
    assert!(browser.move_tab_to_space(a, work));
    assert_eq!(urls(&browser), ["https://b.example/"]);
    assert_eq!(browser.active_tab().map(Tab::id), Some(b));
    browser.focus_space(work);
    assert_eq!(urls(&browser), ["https://a.example/"]);
    assert!(!browser.move_tab_to_space(a, work));
}

#[test]
fn moving_the_active_split_pane_keeps_the_other_pane_on_screen() {
    let (mut browser, work) = two_spaces();
    let a = browser.open_tab("https://a.example/").unwrap();
    let b = browser.open_tab("https://b.example/").unwrap();
    browser.begin_split(a, 0);
    browser.place_split(b, 1);
    assert_eq!(browser.active_tab().map(Tab::id), Some(b));

    assert!(browser.move_tab_to_space(b, work));
    assert_eq!(browser.active_tab().map(Tab::id), Some(a));
    assert!(browser.displayed_split().is_none());
    assert_eq!(urls(&browser), ["https://a.example/"]);
    browser.focus_space(work);
    assert_eq!(urls(&browser), ["https://b.example/"]);
}

#[test]
fn deleting_a_space_moves_its_tabs_to_a_neighbour() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    browser.open_tab("https://work.example/").unwrap();
    let first = browser.spaces().first();
    assert_eq!(browser.delete_space(work), Some(first));
    assert_eq!(browser.active_space(), first);
    assert_eq!(
        urls(&browser),
        ["https://home.example/", "https://work.example/"]
    );
    assert_eq!(browser.delete_space(first), None);
}

#[test]
fn deleting_a_background_space_keeps_the_one_on_screen() {
    let (mut browser, work) = two_spaces();
    let home = browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    browser.open_tab("https://work.example/").unwrap();
    browser.focus_space(browser.spaces().first());
    browser.delete_space(work);
    assert_eq!(browser.active_tab().map(Tab::id), Some(home));
    assert_eq!(browser.tabs().len(), 2);
}

#[test]
fn folders_travel_with_their_space() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    let a = browser.open_tab("https://a.example/").unwrap();
    let b = browser.open_tab("https://b.example/").unwrap();
    browser.create_folder(&[a, b], "Pair").unwrap();
    assert_eq!(browser.section_root(TabSection::Regular).len(), 1);
    browser.focus_space(browser.spaces().first());
    assert_eq!(browser.section_root(TabSection::Regular).len(), 1);
    assert_eq!(urls(&browser), ["https://home.example/"]);
    browser.focus_space(work);
    assert_eq!(browser.section_root(TabSection::Regular).len(), 1);
    assert_eq!(browser.folders().len(), 1);
}

#[test]
fn reordering_spaces_keeps_every_tab() {
    let (mut browser, work) = two_spaces();
    browser.open_tab("https://home.example/").unwrap();
    browser.focus_space(work);
    browser.open_tab("https://work.example/").unwrap();
    browser.move_space(work, 0);
    assert_eq!(browser.spaces().first(), work);
    assert_eq!(browser.tabs().len(), 2);
    assert_eq!(urls(&browser), ["https://work.example/"]);
}

#[test]
fn private_windows_keep_one_space() {
    let mut browser = Browser {
        private: true,
        ..Browser::default()
    };
    assert!(
        browser
            .create_space("Nope", None, None, elaris_core::context::ProfileId::DEFAULT)
            .is_none()
    );
}

/// A browser whose second space, Work, browses with a second profile.
fn space_of_other_profile() -> (Browser, elaris_session::spaces::SpaceId, ProfileId) {
    let mut browser = Browser::default();
    let other = crate::profiles::other_profile_id();
    browser.add_profile(other, None);
    let work = browser.create_space("Work", None, None, other).unwrap();
    (browser, work, other)
}

#[test]
fn a_foreign_favourite_needs_a_destination_and_cannot_stay_selected_when_hidden() {
    let (mut browser, work, other) = space_of_other_profile();
    let home = browser.spaces().first();
    browser.focus_space(work);
    let tab = browser.open_tab("https://work.example/").unwrap();
    browser.move_tab_to_space(tab, home);
    browser.focus_space(home);
    browser.activate_tab(tab);
    browser.move_tab_to(tab, TabSection::Favourite, 0).unwrap();
    assert!(browser.active_tab().is_none());
    browser.focus_space(work);
    assert_eq!(browser.shown_tabs()[0].id(), tab);
    browser.move_tab_to(tab, TabSection::Regular, 0).unwrap();
    browser.set_space_profile(work, ProfileId::DEFAULT);
    assert_eq!(browser.tab(tab).unwrap().profile(), other);
    assert!(browser.move_tab_to(tab, TabSection::Favourite, 0).is_err());
    assert!(browser.shows(browser.tab(tab).unwrap()));
}

#[test]
fn a_tab_moving_to_a_space_of_another_profile_keeps_its_view_and_owner() {
    let (mut browser, fake) = super::connected();
    let other = crate::profiles::other_profile_id();
    browser.add_profile(other, None);
    let work = browser.create_space("Work", None, None, other).unwrap();
    let tab = browser.open_tab("https://a.example/page").unwrap();
    browser.poll();
    super::sent(&fake);
    assert!(browser.move_tab_to_space(tab, work));
    let moved = browser.tab(tab).unwrap();
    assert_eq!(moved.space(), work);
    assert_eq!(moved.profile(), ProfileId::DEFAULT);
    assert!(
        !super::sent(&fake)
            .iter()
            .any(|command| matches!(command, Command::Close(_) | Command::Open(..))),
        "the live view moves as it is"
    );
}

#[test]
fn a_space_holds_tabs_of_several_profiles() {
    let (mut browser, work, other) = space_of_other_profile();
    let home = browser.open_tab("https://home.example/").unwrap();
    assert!(browser.move_tab_to_space(home, work));
    browser.focus_space(work);
    let own = browser.open_tab("https://work.example/").unwrap();
    let shown: Vec<_> = browser.shown_tabs().iter().map(Tab::id).collect();
    assert_eq!(shown, [home, own]);
    assert_eq!(browser.tab(own).unwrap().profile(), other);
    assert!(browser.differs_from_space_profile(browser.tab(home).unwrap()));
    assert!(!browser.differs_from_space_profile(browser.tab(own).unwrap()));
}

#[test]
fn changing_a_space_profile_leaves_its_tabs_alone() {
    let (mut browser, _, other) = space_of_other_profile();
    let first = browser.spaces().first();
    let web = browser.open_tab("https://a.example/").unwrap();
    browser.set_space_profile(first, other);
    assert_eq!(browser.active_profile(), other);
    assert_eq!(browser.tab(web).unwrap().profile(), ProfileId::DEFAULT);
    assert_eq!(browser.active_tab().map(Tab::id), Some(web));
    let fresh = browser.open_tab("https://b.example/").unwrap();
    assert_eq!(browser.tab(fresh).unwrap().profile(), other);
}

#[test]
fn deleting_a_space_moves_its_tabs_to_a_neighbour_with_their_owners() {
    let (mut browser, work, other) = space_of_other_profile();
    let first = browser.spaces().first();
    let home = browser.open_tab("https://home.example/").unwrap();
    assert_eq!(browser.delete_space(first), Some(work));
    assert_eq!(browser.tab(home).unwrap().space(), work);
    assert_eq!(browser.tab(home).unwrap().profile(), ProfileId::DEFAULT);
    assert_eq!(browser.active_profile(), other);
}

#[test]
fn other_profiles_favourites_stay_behind_every_tab_after_a_relayout() {
    let (mut browser, work, other) = space_of_other_profile();
    browser.focus_space(work);
    let theirs = browser.open_tab("https://theirs.example/").unwrap();
    browser
        .move_tab_to(theirs, TabSection::Favourite, 0)
        .unwrap();
    browser.focus_space(browser.spaces().first());
    let ours = browser.open_tab("https://ours.example/").unwrap();
    browser.move_tab_to(ours, TabSection::Favourite, 0).unwrap();
    browser.open_tab("https://regular.example/").unwrap();
    let order: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
    assert_eq!(order.first(), Some(&ours));
    assert_eq!(order.last(), Some(&theirs));
    assert_eq!(browser.tab(theirs).unwrap().profile(), other);
}

#[test]
fn a_page_a_work_tab_opens_after_switching_away_lands_in_work() {
    let (mut browser, fake) = super::connected();
    let other = crate::profiles::other_profile_id();
    browser.add_profile(other, None);
    let work = browser.create_space("Work", None, None, other).unwrap();
    browser.focus_space(work);
    let source = browser.open_tab("https://work.example/").unwrap();
    browser.focus_space(browser.spaces().first());
    fake.updates
        .send(crate::engine::Update::NewTab(
            source,
            "https://work.example/next".into(),
            1,
            false,
        ))
        .unwrap();
    browser.poll();
    let opened = browser
        .tabs()
        .iter()
        .find(|tab| tab.url == "https://work.example/next")
        .unwrap();
    assert_eq!(opened.space(), work);
    assert_eq!(opened.profile(), other);
    assert_ne!(
        browser.active_space(),
        work,
        "a background tab does not switch spaces"
    );
}

#[test]
fn each_profile_paces_its_own_pages_to_the_display() {
    let (mut browser, fake) = super::connected();
    let ours = browser.open_tab("https://home.example/").unwrap();
    let other = crate::profiles::other_profile_id();
    browser.add_profile(other, None);
    let work = browser.create_space("Work", None, None, other).unwrap();
    browser.focus_space(work);
    let theirs = browser.open_tab("https://work.example/").unwrap();
    super::sent(&fake);
    browser.set_display(165.0.into());
    let sent = super::sent(&fake);
    assert!(sent.contains(&Command::SetDisplay(vec![ours], 165.0.into())));
    assert!(sent.contains(&Command::SetDisplay(vec![theirs], 165.0.into())));
}

#[test]
fn a_popup_browses_with_its_openers_profile_not_its_spaces() {
    let (mut browser, _work, other) = space_of_other_profile();
    let space = browser.active_space();
    let opener = browser
        .restore_tab_into(
            "https://a.example/",
            "",
            false,
            TabSection::Regular,
            space,
            other,
        )
        .unwrap();
    browser.insert_popup(opener, 1, false);
    let popup = browser.tabs().last().unwrap();
    assert_ne!(popup.id(), opener);
    assert_eq!((popup.space(), popup.profile()), (space, other));
}

#[test]
fn a_profile_is_let_go_once_no_space_or_tab_uses_it() {
    let (mut browser, work, other) = space_of_other_profile();
    let home = browser.spaces().first();
    let tab = browser
        .restore_tab_into(
            "https://work.example/",
            "",
            true,
            TabSection::Regular,
            home,
            other,
        )
        .unwrap();
    browser.set_space_profile(work, ProfileId::DEFAULT);
    assert!(
        browser
            .retire_unused_profiles(|profile| profile == ProfileId::DEFAULT)
            .is_empty(),
        "a Work tab still uses it"
    );
    browser.close_tab(tab);
    assert_eq!(
        browser.retire_unused_profiles(|profile| profile == ProfileId::DEFAULT),
        [other]
    );
    assert_eq!(browser.profile_by_raw(other.raw()), None);
}

#[test]
fn the_last_space_of_a_profile_names_the_favourites_it_alone_shows() {
    let (mut browser, work, other) = space_of_other_profile();
    let home = browser.spaces().first();
    browser
        .restore_tab_into(
            "https://work.example/",
            "Work mail",
            true,
            TabSection::Favourite,
            work,
            other,
        )
        .unwrap();
    assert_eq!(browser.favourites_stranded_by(work, None), ["Work mail"]);
    assert_eq!(
        browser.favourites_stranded_by(work, Some(ProfileId::DEFAULT)),
        ["Work mail"]
    );
    assert!(browser.favourites_stranded_by(work, Some(other)).is_empty());
    assert!(browser.favourites_stranded_by(home, None).is_empty());

    let second = browser.create_space("Work 2", None, None, other).unwrap();
    assert!(browser.favourites_stranded_by(work, None).is_empty());
    assert!(browser.favourites_stranded_by(second, None).is_empty());
}
