// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::engine::{Command, Engine, FakeEngine, TabUpdate, Update, ViewCommand};
use crate::omnibox;
use crate::shortcuts::{Shortcut, dispatch};
use crate::storage::SessionTab;
use crate::tab::{TabId, TabSection};
use elaris_core::settings::PinnedClose;

const HOME: &str = "https://home.example/";
const DEEP: &str = "https://home.example/deep/page";

/// A window showing a pinned tab that has wandered off its pinned page, beside a regular tab.
fn window(engine: bool) -> (AppState, Option<FakeEngine>, TabId, TabId) {
    let mut state = AppState::new(Some(HOME));
    let fake = engine.then(|| {
        let (engine, fake) = Engine::fake();
        state.browser.connect(engine);
        fake
    });
    let pinned = state.browser.active_tab().unwrap().id();
    state
        .browser
        .move_tab_to(pinned, TabSection::Pinned, 0)
        .unwrap();
    let regular = state.browser.open_tab("https://other.example/").unwrap();
    let tab = state.browser.tab_mut(pinned).unwrap();
    tab.update(TabUpdate::Navigation(DEEP.into()));
    tab.update(TabUpdate::History {
        back: true,
        forward: false,
    });
    state.activate(pinned);
    if let Some(fake) = &fake {
        fake.commands.try_iter().count();
    }
    (state, fake, pinned, regular)
}

/// Lets the page unload, as Ladybird's beforeunload check answers.
fn approve_close(state: &mut AppState, fake: &FakeEngine, tab: TabId) {
    assert!(
        fake.commands
            .try_iter()
            .any(|command| command == Command::PreflightClose(tab))
    );
    fake.updates.send(Update::CloseDecision(tab, true)).unwrap();
    let polled = state.browser.poll();
    state.poll_tab_close(&polled, &mut Tx::default());
}

fn answer_sleep(state: &mut AppState, fake: &FakeEngine, tab: TabId, kept: bool) {
    fake.updates
        .send(Update::Tab(tab, TabUpdate::Slept { kept, blockers: 0 }))
        .unwrap();
    state.browser.poll();
}

#[test]
fn pinning_keeps_the_page_to_go_back_to_and_unpinning_forgets_it() {
    let mut tab = crate::tab::Tab::new(TabId::from_raw(1), HOME.to_owned());
    tab.set_section(TabSection::Favourite);
    tab.url = format!("{HOME}#section");
    assert!(!tab.left_pinned_page());
    tab.url = DEEP.to_owned();
    assert!(tab.left_pinned_page());

    // Moving between Favourites and Pinned keeps the pinned page.
    tab.set_section(TabSection::Pinned);
    assert_eq!(tab.pinned_page().unwrap().url, HOME);
    tab.pin_current_page();
    assert!(!tab.left_pinned_page());

    tab.set_section(TabSection::Regular);
    assert!(tab.pinned_page().is_none());
}

#[test]
fn the_pinned_page_keeps_its_icon_after_the_tab_moves_on() {
    let mut tab = crate::tab::Tab::new(TabId::from_raw(1), HOME.to_owned());
    tab.set_favicon(Some(std::sync::Arc::new(crate::storage::SessionFavicon {
        width: 1,
        height: 1,
        rgba: vec![0; 4],
    })));
    tab.set_section(TabSection::Pinned);
    tab.url = DEEP.to_owned();
    tab.set_favicon(None);
    assert!(tab.pinned_page().unwrap().favicon.is_some());

    tab.pin_current_page();
    assert!(tab.pinned_page().unwrap().favicon.is_none());
}

#[test]
fn closing_a_pinned_tab_switches_away_and_resets_it_asleep() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    let tab = state.browser.tab(pinned).unwrap();
    assert_eq!(tab.section(), TabSection::Pinned);
    assert!(tab.asleep);
    assert_eq!(tab.url, HOME);
    assert!(!tab.can_go_back);
    // A fresh page, not history kept from before.
    assert_eq!(tab.engine.pending_load.as_deref(), Some(HOME));
    assert!(!tab.engine.restore);
}

#[test]
fn closing_a_pinned_tab_whose_page_asked_to_stay_still_resets_it_off_screen() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.close(pinned);
    // The page's "Leave site?" dialog brings the tab back on screen.
    state.browser.activate_tab(pinned);
    approve_close(&mut state, &fake, pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    let tab = state.browser.tab(pinned).unwrap();
    assert!(tab.asleep);
    assert_eq!(tab.url, HOME);
    // The pinned page waits until the tab is shown.
    assert_eq!(tab.engine.pending_load.as_deref(), Some(HOME));
}

#[test]
fn reset_and_switch_keeps_the_pinned_page_loaded_in_the_background() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.settings.pinned_close = PinnedClose::ResetSwitch;
    state.close(pinned);
    // The page's "Leave site?" dialog brings the tab back on screen.
    state.browser.activate_tab(pinned);
    approve_close(&mut state, &fake, pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    let tab = state.browser.tab(pinned).unwrap();
    assert_eq!(tab.url, HOME);
    assert!(!tab.can_go_back);
    assert!(!tab.asleep);
    assert!(!tab.engine.deferred_load);
    assert!(
        fake.commands
            .try_iter()
            .any(|command| matches!(command, Command::Open(id, ..) if id == pinned))
    );
}

#[test]
fn sleep_and_switch_keeps_the_page_the_tab_was_on() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.settings.pinned_close = PinnedClose::SleepSwitch;
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    assert!(fake.commands.try_iter().any(|command| command
        == Command::View(
            pinned,
            ViewCommand::Sleep {
                memory_pressure: true,
                force: true
            }
        )));
    answer_sleep(&mut state, &fake, pinned, true);
    let tab = state.browser.tab(pinned).unwrap();
    assert!(tab.asleep);
    assert_eq!(tab.url, DEEP);
    assert!(tab.engine.restore);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
}

#[test]
fn sleep_and_switch_sleeps_a_page_memory_saver_found_busy() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.settings.pinned_close = PinnedClose::SleepSwitch;
    state.activate(regular);
    assert!(state.browser.sleep_tab(pinned, false, false));
    state.activate(pinned);
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    fake.commands.try_iter().count();

    // Ladybird keeps the page for Memory Saver, so Elaris asks again as the user did.
    answer_sleep(&mut state, &fake, pinned, false);
    assert!(!state.browser.tab(pinned).unwrap().asleep);
    assert!(fake.commands.try_iter().any(|command| command
        == Command::View(
            pinned,
            ViewCommand::Sleep {
                memory_pressure: true,
                force: true
            }
        )));
    answer_sleep(&mut state, &fake, pinned, true);
    let tab = state.browser.tab(pinned).unwrap();
    assert!(tab.asleep);
    assert_eq!(tab.url, DEEP);
    assert!(tab.engine.restore);
}

#[test]
fn the_other_close_settings_reset_switch_or_close_the_tab() {
    let (mut state, _, pinned, _) = window(false);
    state.settings.pinned_close = PinnedClose::Reset;
    state.close(pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(pinned));
    assert_eq!(state.browser.tab(pinned).unwrap().url, HOME);
    assert!(!state.browser.tab(pinned).unwrap().can_go_back);

    let (mut state, _, pinned, regular) = window(false);
    state.settings.pinned_close = PinnedClose::ResetSwitch;
    state.close(pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    assert_eq!(state.browser.tab(pinned).unwrap().url, HOME);

    let (mut state, _, pinned, regular) = window(false);
    state.settings.pinned_close = PinnedClose::Switch;
    state.close(pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    assert_eq!(state.browser.tab(pinned).unwrap().url, DEEP);

    let (mut state, _, pinned, _) = window(false);
    state.settings.pinned_close = PinnedClose::Close;
    state.close(pinned);
    assert!(state.browser.tab(pinned).is_none());
    assert_eq!(state.recently_closed().len(), 1);
    // Reopened, it is still pinned on the page it had, not the one it was on.
    let reopened = state.reopen_recently_closed(0).unwrap();
    let tab = state.browser.tab(reopened).unwrap();
    assert_eq!(
        (tab.url.as_str(), tab.section()),
        (DEEP, TabSection::Pinned)
    );
    assert_eq!(tab.pinned_page().unwrap().url, HOME);
}

#[test]
fn closing_a_pinned_tab_in_a_split_keeps_the_split_for_later() {
    let (mut state, _, pinned, regular) = window(false);
    state.settings.pinned_close = PinnedClose::Switch;
    let third = state.browser.open_tab("https://third.example/").unwrap();
    state.browser.begin_split(third, 0);
    state.browser.place_split(pinned, 1);
    state.browser.activate_tab(third);
    state.close(pinned);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
    assert!(state.browser.displayed_split().is_none());
    state.activate(pinned);
    assert_eq!(state.browser.visible_tabs(), [Some(third), Some(pinned)]);
}

#[test]
fn pinning_or_unpinning_one_tab_of_a_split_moves_the_whole_split() {
    let (mut state, _, pinned, regular) = window(false);
    let third = state.browser.open_tab("https://third.example/").unwrap();
    state.browser.activate_tab(regular);
    state.browser.place_split(third, 1);
    let section = |state: &AppState, id| state.browser.tab(id).unwrap().section();

    state.move_tab_to_section_animated(third, TabSection::Pinned, &mut Tx::default());
    assert_eq!(section(&state, regular), TabSection::Pinned);
    let pinned_order: Vec<_> = state
        .browser
        .section_tabs(TabSection::Pinned)
        .map(Tab::id)
        .collect();
    assert_eq!(pinned_order, [pinned, third, regular]);

    state.move_tab_to_section_animated(regular, TabSection::Regular, &mut Tx::default());
    assert_eq!(section(&state, third), TabSection::Regular);
    assert_eq!(section(&state, pinned), TabSection::Pinned);

    // A favourite is a tile of its own: its split partner stays where it is.
    state.move_tab_to_section_animated(third, TabSection::Favourite, &mut Tx::default());
    assert_eq!(section(&state, regular), TabSection::Regular);
}

#[test]
fn every_switching_close_lands_on_a_sleeping_neighbour() {
    for behaviour in [
        PinnedClose::ResetSleepSwitch,
        PinnedClose::ResetSwitch,
        PinnedClose::SleepSwitch,
    ] {
        let (mut state, fake, pinned, regular) = window(true);
        let fake = fake.unwrap();
        state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
        state.browser.tab_mut(regular).unwrap().asleep = true;
        state.settings.pinned_close = behaviour;
        state.close(pinned);
        approve_close(&mut state, &fake, pinned);
        assert_eq!(
            state.browser.active_tab().map(Tab::id),
            Some(regular),
            "{behaviour:?}"
        );
    }
}

#[test]
fn a_pinned_tab_whose_page_stays_keeps_its_split() {
    let (mut state, fake, pinned, _) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    let third = state.browser.open_tab("https://third.example/").unwrap();
    state.browser.begin_split(third, 0);
    state.browser.place_split(pinned, 1);
    state.close(pinned);
    fake.updates
        .send(Update::CloseDecision(pinned, false))
        .unwrap();
    let polled = state.browser.poll();
    state.poll_tab_close(&polled, &mut Tx::default());
    assert!(state.browser.displayed_split().is_some());
    assert_eq!(state.browser.tab(pinned).unwrap().url, DEEP);
}

#[test]
fn closing_a_lone_pinned_tab_leaves_the_blank_page_and_resets_it_asleep() {
    let (mut state, fake, pinned, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.close_tab(regular);
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    assert!(state.browser.active_tab().is_none());
    assert!(!state.omnibox.open);
    let tab = state.browser.tab(pinned).unwrap();
    assert!(tab.asleep);
    assert_eq!(tab.url, HOME);
    assert!(!tab.can_go_back);
}

#[test]
fn a_reset_leaves_nothing_of_the_old_page_and_is_saved() {
    let (mut state, _, pinned, _) = window(false);
    let tab = state.browser.tab_mut(pinned).unwrap();
    tab.muted = true;
    tab.update(TabUpdate::PlayingAudio(true));
    tab.update(TabUpdate::WebFullscreen(true));
    tab.surface.fake_frame();
    let revision = state.browser.session_revision();

    state.browser.reset_to_pinned_page(pinned, true).unwrap();
    let tab = state.browser.tab(pinned).unwrap();
    assert_eq!(
        (tab.url.as_str(), tab.section()),
        (HOME, TabSection::Pinned)
    );
    assert!(tab.muted);
    assert!(!tab.playing_audio && !tab.web_fullscreen);
    // A new surface, so the old page's last frame isn't shown while the pinned page loads.
    assert_eq!(tab.surface.frames(), 0);
    assert_ne!(state.browser.session_revision(), revision);
}

#[test]
fn a_reset_waits_for_the_page_to_agree_to_unload() {
    let (mut state, fake, pinned, _) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    let decide = |state: &mut AppState, approved| {
        state.reset_pinned(pinned);
        assert!(
            fake.commands
                .try_iter()
                .any(|command| command == Command::PreflightClose(pinned))
        );
        assert_eq!(state.browser.tab(pinned).unwrap().url, DEEP);
        fake.updates
            .send(Update::CloseDecision(pinned, approved))
            .unwrap();
        let polled = state.browser.poll();
        state.poll_tab_close(&polled, &mut Tx::default());
        state.browser.tab(pinned).unwrap().url.clone()
    };
    assert_eq!(decide(&mut state, false), DEEP);
    assert_eq!(decide(&mut state, true), HOME);
}

#[test]
fn a_reset_starts_find_over_on_the_pinned_page() {
    let (mut state, fake, pinned, _) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.open_find(&mut Tx::default());
    state.find_input.replace_text("alpha");
    state.find_input_changed();
    state.reset_pinned(pinned);
    approve_close(&mut state, &fake, pinned);
    assert!(state.find_open);
    assert!(state.find_input.text.is_empty());
    assert_eq!(state.browser.tab(pinned).unwrap().url, HOME);
}

#[test]
fn closing_again_while_ladybird_decides_on_sleep_waits_for_its_answer() {
    let (mut state, fake, pinned, _) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(pinned).unwrap().engine.pending_load = None;
    state.settings.pinned_close = PinnedClose::SleepSwitch;
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    state.activate(pinned);
    state.close(pinned);
    approve_close(&mut state, &fake, pinned);
    assert!(!state.browser.tab(pinned).unwrap().asleep);
    answer_sleep(&mut state, &fake, pinned, true);
    assert!(state.browser.tab(pinned).unwrap().asleep);
}

#[test]
fn another_site_typed_into_a_pinned_tab_opens_beside_it() {
    let (mut state, _, pinned, _) = window(false);
    state.settings.pinned_other_sites_in_new_tab = true;
    state.open_omnibox(omnibox::Mode::Current);
    state
        .omnibox
        .input
        .replace_text("https://elsewhere.example/".to_owned());
    state.submit_omnibox();
    assert_ne!(state.browser.active_tab().map(Tab::id), Some(pinned));
    assert_eq!(state.browser.tab(pinned).unwrap().url, DEEP);

    // The same site stays in the pinned tab, and the setting can turn the rule off.
    state.activate(pinned);
    state.open_omnibox(omnibox::Mode::Current);
    state
        .omnibox
        .input
        .replace_text("https://home.example/other".to_owned());
    state.submit_omnibox();
    assert_eq!(active_url(&state), "https://home.example/other");
    state.settings.pinned_other_sites_in_new_tab = false;
    state.open_omnibox(omnibox::Mode::Current);
    state
        .omnibox
        .input
        .replace_text("https://elsewhere.example/".to_owned());
    state.submit_omnibox();
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(pinned));

    // An IP address is a site of its own too.
    state.settings.pinned_other_sites_in_new_tab = true;
    state
        .browser
        .navigate(pinned, "http://[::1]:8000/a")
        .unwrap();
    state.open_omnibox(omnibox::Mode::Current);
    state
        .omnibox
        .input
        .replace_text("http://[::1]:8000/b".to_owned());
    state.submit_omnibox();
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(pinned));
    assert_eq!(active_url(&state), "http://[::1]:8000/b");

    // A backslash ends the host, so a pinned site named after it is someone else's address.
    state
        .browser
        .navigate(pinned, "https://home.example/")
        .unwrap();
    state.open_omnibox(omnibox::Mode::Current);
    state
        .omnibox
        .input
        .replace_text("http://[::1]\\x@home.example/".to_owned());
    state.submit_omnibox();
    assert_ne!(state.browser.active_tab().map(Tab::id), Some(pinned));
    assert_eq!(
        state.browser.tab(pinned).unwrap().url,
        "https://home.example/"
    );
}

#[test]
fn pinned_tabs_restore_on_their_pinned_page_when_asked() {
    let saved = |state: &AppState| {
        let session = state.session_snapshot();
        assert_eq!(session.pinned, [0]);
        session
    };
    let (state, _, _, _) = window(false);
    let session = saved(&state);
    assert_eq!(session.tabs[0].url, DEEP);
    assert_eq!(session.tabs[0].pinned_page.as_ref().unwrap().url, HOME);

    let mut restored = AppState::new(None);
    restored.restore_session(&session);
    let tab = &restored.browser.tabs()[0];
    assert_eq!(
        (tab.section(), tab.url.as_str()),
        (TabSection::Pinned, DEEP)
    );
    assert!(tab.left_pinned_page());

    let mut restored = AppState::new(None);
    restored.settings.pinned_restore_home = true;
    restored.restore_session(&session);
    let tab = &restored.browser.tabs()[0];
    assert_eq!(tab.url, HOME);
    assert_eq!(tab.pinned_page().unwrap().url, HOME);
}

#[test]
fn a_saved_favourite_without_a_pinned_page_is_pinned_where_it_was() {
    let tab = SessionTab {
        url: DEEP.into(),
        title: "Deep".into(),
        pinned_page: None,
        favicon: None,
    };
    let session = Session::new_with_sections(vec![tab], 0, vec![0], Vec::new());
    let mut state = AppState::new(None);
    state.restore_session(&session);
    let tab = &state.browser.tabs()[0];
    assert_eq!(tab.section(), TabSection::Favourite);
    assert_eq!(tab.pinned_page().unwrap().url, DEEP);
}

#[test]
fn the_close_shortcut_asks_before_closing_a_pinned_tab() {
    let (mut state, _, pinned, regular) = window(false);
    state.settings.pinned_close = PinnedClose::Close;
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert!(state.browser.tab(pinned).is_some());
    let asking = &state.toasts.shown.last().unwrap().toast.message;
    assert!(
        asking.ends_with("again to close this pinned tab"),
        "{asking}"
    );

    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert!(state.browser.tab(pinned).is_none());
    assert!(
        state.toasts.shown.is_empty(),
        "closing takes the prompt away"
    );

    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert!(
        state.browser.tab(regular).is_none(),
        "a regular tab closes at once"
    );
}

#[test]
fn the_close_shortcut_asks_only_when_it_would_reset_an_away_pinned_tab() {
    let (mut state, _, pinned, _) = window(false);
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::Close, &mut tx);
    let asking = &state.toasts.shown.last().unwrap().toast.message;
    assert!(
        asking.ends_with("again to reset this pinned tab"),
        "{asking}"
    );
    assert!(state.browser.tab(pinned).unwrap().left_pinned_page());

    let (mut state, _, pinned, _) = window(false);
    let tab = state.browser.tab_mut(pinned).unwrap();
    tab.update(TabUpdate::Navigation(
        tab.pinned_page().unwrap().url.clone(),
    ));
    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert!(
        state.toasts.shown.is_empty(),
        "a pinned tab on its pinned page loses nothing"
    );
    assert_ne!(state.browser.active_tab().map(|tab| tab.id()), Some(pinned));
}

#[test]
fn changing_the_close_setting_takes_the_close_prompt_away() {
    let (mut state, _, _, _) = window(false);
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert_eq!(state.toasts.shown.len(), 1);
    state.set_pinned_close(PinnedClose::Close);
    assert!(state.toasts.shown.is_empty());
    assert!(state.close_prompt.is_none());
}

#[test]
fn a_blank_pinned_tab_survives_a_horizontal_startup() {
    let (mut state, _, pinned, _) = window(false);
    state.browser.tab_mut(pinned).unwrap().url = "about:blank".to_owned();
    let session = state.session_snapshot();
    let mut restored = AppState::new(None);
    restored.set_tab_layout(elaris_core::settings::TabLayout::Horizontal);
    restored.settings.open_tab_on_startup = false;
    restored.restore_session(&session);
    assert_eq!(restored.browser.tabs()[0].section(), TabSection::Pinned);
}

#[test]
fn the_close_shortcut_asks_again_once_the_prompt_leaves() {
    let (mut state, _, pinned, _) = window(false);
    state.settings.pinned_close = PinnedClose::Close;
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::Close, &mut tx);
    state.toasts.settle(f64::INFINITY);
    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert!(state.browser.tab(pinned).is_some());
    assert_eq!(state.toasts.shown.len(), 1);
}

#[test]
fn the_back_shortcut_puts_a_pinned_tab_on_its_pinned_page() {
    let (mut state, _, pinned, regular) = window(false);
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::BackToPinnedPage, &mut tx);
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(pinned));
    assert_eq!(active_url(&state), HOME);

    state.activate(regular);
    dispatch(&mut state, Shortcut::BackToPinnedPage, &mut tx);
    assert_eq!(
        active_url(&state),
        "https://other.example/",
        "a regular tab has no pinned page"
    );
}

#[test]
fn the_close_for_good_shortcut_closes_a_pinned_tab_in_one_press() {
    let (mut state, _, pinned, regular) = window(false);
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::Close, &mut tx);
    assert_eq!(state.toasts.shown.len(), 1);

    dispatch(&mut state, Shortcut::ClosePinnedTab, &mut tx);
    assert!(state.browser.tab(pinned).is_none());
    assert!(
        state.toasts.shown.is_empty() && state.close_prompt.is_none(),
        "closing takes the prompt away"
    );
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(regular));
}

#[test]
fn the_pin_shortcut_pins_and_unpins_the_active_tab() {
    let (mut state, _, pinned, regular) = window(false);
    let section = |state: &AppState, tab| state.browser.tab(tab).unwrap().section();
    let mut tx = Tx::default();
    dispatch(&mut state, Shortcut::TogglePin, &mut tx);
    assert_eq!(section(&state, pinned), TabSection::Regular);

    state.activate(regular);
    dispatch(&mut state, Shortcut::TogglePin, &mut tx);
    assert_eq!(section(&state, regular), TabSection::Pinned);

    state.browser.private = true;
    state.activate(pinned);
    dispatch(&mut state, Shortcut::TogglePin, &mut tx);
    assert_eq!(
        section(&state, pinned),
        TabSection::Regular,
        "private windows keep no pinned tabs"
    );
}

#[test]
fn memory_savers_sleep_waits_while_the_user_asks_the_page_to_sleep() {
    let (mut state, fake, _, regular) = window(true);
    let fake = fake.unwrap();
    state.browser.tab_mut(regular).unwrap().engine.pending_load = None;
    assert!(state.browser.sleep_tab(regular, false, false));
    state.sleep_now(regular);
    assert!(state.browser.tab(regular).unwrap().awaiting_close);

    // Memory Saver's answer arrives first: the page's leave prompt still needs its answer.
    answer_sleep(&mut state, &fake, regular, true);
    assert!(!state.browser.tab(regular).unwrap().asleep);

    approve_close(&mut state, &fake, regular);
    assert!(fake.commands.try_iter().any(|command| command
        == Command::View(
            regular,
            ViewCommand::Sleep {
                memory_pressure: true,
                force: true
            }
        )));
    answer_sleep(&mut state, &fake, regular, true);
    assert!(state.browser.tab(regular).unwrap().asleep);
}

#[test]
fn dragging_a_parked_pinned_split_shows_both_tabs_in_the_card() {
    use elaris_ui::{Env, Runtime};

    let (mut state, _, pinned, regular) = window(false);
    let third = state.browser.open_tab("https://third.example/").unwrap();
    state
        .browser
        .move_tab_to(third, TabSection::Pinned, 1)
        .unwrap();
    state.activate(pinned);
    state.place_split_tab(third, 1);
    state.browser.park_split();
    state.activate(regular);
    assert!(state.browser.split.is_none());
    let mut runtime = Runtime::new(state, crate::ui::view, (960.0, 640.0), Env::new(false, 1.0));
    runtime.frame(0.0);
    let rect = |runtime: &Runtime<AppState>, key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .map(|element| element.rect)
    };
    // The pane's edge, clear of the back badge on its icon.
    let [x, y, _, h] = rect(&runtime, &format!("tab-{}", pinned.raw())).unwrap();
    let [x, y] = [x + 4.0, y + h / 2.0];
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(0.0);
    runtime.pointer_move(x + 30.0, y);
    runtime.frame(0.016);
    runtime.pointer_move(x + 60.0, y + 40.0);
    runtime.frame(0.032);
    let layer = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("tab-drag-visual"))
        .unwrap()
        .path;
    let mut labels: Vec<_> = runtime
        .elements()
        .into_iter()
        .filter(|element| element.path.starts_with(&layer) && element.text.is_some())
        .map(|element| (element.rect[0], element.text.unwrap()))
        .collect();
    labels.sort_by(|a, b| a.0.total_cmp(&b.0));
    let label = |id: TabId| runtime.state.browser.tab(id).unwrap().label().to_owned();
    assert_eq!(
        labels.into_iter().map(|(_, text)| text).collect::<Vec<_>>(),
        vec![label(pinned), label(third)]
    );
}
