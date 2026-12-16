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
fn a_page_moving_to_a_space_of_another_profile_reopens_fresh_there() {
    let (mut browser, work, other) = space_of_other_profile();
    let tab = browser.open_tab("https://a.example/page").unwrap();
    assert!(browser.move_tab_to_space(tab, work));
    assert!(browser.tab(tab).is_none(), "the source closes");
    let moved: Vec<_> = browser
        .tabs()
        .iter()
        .filter(|tab| tab.space() == work)
        .collect();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].url, "https://a.example/page");
    assert_eq!(moved[0].profile(), other);
}

#[test]
fn a_page_without_a_web_address_stays_when_it_cannot_reopen_in_another_profile() {
    let (mut browser, work, _) = space_of_other_profile();
    let tab = browser.open_tab("about:blank").unwrap();
    assert!(!browser.move_tab_to_space(tab, work));
    assert_eq!(browser.tab(tab).unwrap().profile(), ProfileId::DEFAULT);
    assert!(browser.tabs().iter().all(|tab| tab.space() != work));
}

#[test]
fn changing_a_space_profile_reopens_its_pages_or_changes_nothing() {
    let (mut browser, _, other) = space_of_other_profile();
    let first = browser.spaces().first();
    let web = browser.open_tab("https://a.example/").unwrap();
    let blank = browser.open_tab("about:blank").unwrap();
    let tabs = browser.tabs_of_space(first);
    assert!(!browser.set_space_profile(first, other, &tabs));
    assert_eq!(browser.space_profile(first), ProfileId::DEFAULT);
    assert!(browser.tab(web).is_some());
    assert_eq!(browser.tabs().len(), 2, "no new tab is left behind");

    browser.close_tab(blank);
    assert!(
        !browser.set_space_profile(first, other, &tabs),
        "the tabs the pages agreed for changed"
    );
    let tabs = browser.tabs_of_space(first);
    assert!(browser.set_space_profile(first, other, &tabs));
    assert_eq!(browser.active_profile(), other);
    assert!(browser.tab(web).is_none());
    assert!(
        browser
            .shown_tabs()
            .iter()
            .all(|tab| tab.profile() == other)
    );
}

#[test]
fn a_page_with_a_login_in_its_address_does_not_reopen_in_another_profile() {
    let (mut browser, work, _) = space_of_other_profile();
    let tab = browser.open_tab("https://user:secret@a.example/").unwrap();
    assert!(!browser.move_tab_to_space(tab, work));
    assert!(browser.tab(tab).is_some());
    assert_eq!(browser.tabs().len(), 1);
}

#[test]
fn a_reopened_page_keeps_only_its_address() {
    let (mut browser, work, _) = space_of_other_profile();
    let tab = browser.open_tab("https://a.example/").unwrap();
    browser.tab_mut(tab).unwrap().title = "Inbox (3) - private".into();
    assert!(browser.move_tab_to_space(tab, work));
    let moved = browser
        .tabs()
        .iter()
        .find(|tab| tab.space() == work)
        .unwrap();
    assert_ne!(moved.title, "Inbox (3) - private");
}

#[test]
fn a_page_moving_to_a_background_space_of_another_profile_opens_at_once() {
    let (mut browser, fake) = super::connected();
    let other = crate::profiles::other_profile_id();
    browser.add_profile(other, None);
    let work = browser.create_space("Work", None, None, other).unwrap();
    let tab = browser.open_tab("https://a.example/").unwrap();
    browser.poll();
    super::sent(&fake);
    assert!(browser.move_tab_to_space(tab, work));
    let fresh = browser
        .tabs()
        .iter()
        .find(|tab| tab.space() == work)
        .unwrap()
        .id();
    assert!(
        super::sent(&fake)
            .iter()
            .any(|command| matches!(command, Command::Open(id, ..) if *id == fresh)),
        "the engine accepts the new view before the old one closes"
    );
    assert!(browser.tab(tab).is_none());
}

#[test]
fn deleting_a_space_moves_its_tabs_only_to_a_space_of_the_same_profile() {
    let (mut browser, work, other) = space_of_other_profile();
    let first = browser.spaces().first();
    let home = browser.open_tab("https://home.example/").unwrap();
    assert_eq!(
        browser.delete_space(first),
        None,
        "only Work is left, in another profile"
    );
    assert_eq!(browser.spaces().len(), 2);
    assert_eq!(browser.tab(home).unwrap().space(), first);

    let spare = browser
        .create_space("Spare", None, None, ProfileId::DEFAULT)
        .unwrap();
    assert_eq!(browser.delete_space(first), Some(spare));
    assert_eq!(browser.tab(home).unwrap().space(), spare);
    assert_eq!(browser.tab(home).unwrap().profile(), ProfileId::DEFAULT);
    assert_eq!(browser.space_profile(work), other);
}

#[test]
fn an_empty_space_can_be_deleted_whatever_the_profiles_beside_it() {
    let (mut browser, work, _) = space_of_other_profile();
    assert_eq!(browser.delete_space(work), Some(browser.spaces().first()));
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
