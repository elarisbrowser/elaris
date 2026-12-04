// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use std::time::{Duration, Instant};

fn answer(browser: &mut Browser, fake: &crate::engine::FakeEngine, id: TabId, kept: bool) {
    fake.updates
        .send(crate::engine::Update::Tab(
            id,
            crate::engine::TabUpdate::Slept {
                kept,
                blockers: if kept { 0 } else { 1 << 7 },
            },
        ))
        .unwrap();
    browser.poll();
}

#[test]
fn a_sleeping_tab_closes_once_ladybird_keeps_its_state_and_restores_it_when_shown() {
    let (mut browser, fake) = ready();
    let first = browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    sent(&fake);

    assert!(browser.sleep_tab(second, true, false));
    assert!(!browser.sleep_tab(second, true, false));
    assert_eq!(
        sent(&fake),
        [view(
            second,
            ViewCommand::Sleep {
                memory_pressure: true,
                force: false
            }
        )]
    );
    assert!(!browser.tab(second).unwrap().asleep);

    answer(&mut browser, &fake, second, true);
    assert!(browser.tab(second).unwrap().asleep);
    assert_eq!(sent(&fake), [Command::Close(second)]);
    // A sleeping tab is told nothing while hidden.
    browser.set_viewport([120.0, 50.0]);
    browser.poll();
    assert_eq!(sent(&fake), [view(first, resize(120, 50, 1.0))]);

    browser.activate_tab(second);
    browser.poll();
    let commands = sent(&fake);
    assert!(commands.contains(&Command::Open(
        second,
        surface(&browser, second),
        false,
        60.0.into()
    )));
    assert!(commands.contains(&view(second, resize(120, 50, 1.0))));
    assert!(commands.contains(&view(
        second,
        ViewCommand::Restore {
            url: "https://example.org".into(),
            history: None
        }
    )));
    assert!(!browser.tab(second).unwrap().asleep);
}

#[test]
fn a_sleeping_tab_given_a_new_address_loads_it_instead_of_its_history() {
    let (mut browser, fake) = ready();
    browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    fake.updates
        .send(crate::engine::Update::Tab(
            second,
            crate::engine::TabUpdate::SessionHistory("history".into()),
        ))
        .unwrap();
    browser.poll();
    browser.sleep_tab(second, false, false);
    answer(&mut browser, &fake, second, true);
    assert!(browser.tab(second).unwrap().engine.restore);
    sent(&fake);

    browser.navigate(second, "example.net").unwrap();
    browser.activate_tab(second);
    browser.poll();
    let commands = sent(&fake);
    assert!(commands.contains(&view(
        second,
        ViewCommand::Load("https://example.net".into())
    )));
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::View(_, ViewCommand::Restore { .. })))
    );
}

#[test]
fn cleared_history_is_neither_restored_nor_saved_again() {
    let (mut browser, fake) = ready();
    let first = browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    let report = |id| {
        fake.updates
            .send(crate::engine::Update::Tab(
                id,
                crate::engine::TabUpdate::SessionHistory("history".into()),
            ))
            .unwrap();
    };
    report(first);
    report(second);
    browser.poll();
    browser.sleep_tab(second, false, false);
    answer(&mut browser, &fake, second, true);
    sent(&fake);

    browser.forget_tab_history();
    assert_eq!(sent(&fake), [Command::ForgetSleep(second)]);
    assert!(browser.tabs().iter().all(|tab| tab.history.is_none()));
    // The open page still holds its pages from before in Ladybird, so they are not kept.
    report(first);
    browser.poll();
    assert_eq!(browser.tab(first).unwrap().history, None);

    // The sleeping tab loads its address alone, and keeps what it reports from then on.
    browser.activate_tab(second);
    browser.poll();
    let commands = sent(&fake);
    assert!(commands.contains(&view(
        second,
        ViewCommand::Load("https://example.org".into())
    )));
    report(second);
    browser.poll();
    assert_eq!(
        browser.tab(second).unwrap().history.as_deref(),
        Some("history")
    );
}

#[test]
fn a_tab_ladybird_keeps_loaded_stays_awake_and_counts_as_just_seen() {
    let (mut browser, fake) = ready();
    browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    let later = Instant::now() + Duration::from_secs(600);
    browser.sleep_tab(second, false, false);
    assert!(browser.sleep_candidates(later).is_empty());
    sent(&fake);

    answer(&mut browser, &fake, second, false);
    assert!(!browser.tab(second).unwrap().asleep);
    assert!(sent(&fake).is_empty());
    assert!(
        browser
            .sleep_candidates(Instant::now())
            .iter()
            .all(|c| c.idle < Duration::from_secs(1))
    );
}

#[test]
fn sleep_handoff_picks_the_nearest_awake_neighbour() {
    let (mut browser, _fake) = ready();
    let [a, b, c] =
        ["a.example", "b.example", "c.example"].map(|address| browser.open_tab(address).unwrap());
    // After the tab, else the nearest one before it, as when closing a tab.
    assert_eq!(browser.awake_neighbour(b), Some(c));
    assert_eq!(browser.awake_neighbour(c), Some(b));
    assert_eq!(browser.awake_neighbour(a), Some(b));

    // Asleep tabs and ones already asked to sleep are skipped.
    browser.tab_mut(a).unwrap().asleep = true;
    assert_eq!(browser.awake_neighbour(b), Some(c));
    browser.sleep_tab(c, false, false);
    let settings = browser.open_tab("elaris://settings").unwrap();
    assert_eq!(browser.awake_neighbour(b), Some(settings));

    // Internal pages count as awake: they never sleep.
    let (mut lone, _fake) = ready();
    let only = lone.open_tab("only.example").unwrap();
    lone.tab_mut(only).unwrap().asleep = true;
    assert_eq!(lone.awake_neighbour(only), None);
    assert_eq!(lone.awake_neighbour(TabId::from_raw(u64::MAX)), None);
}

#[test]
fn showing_no_tab_keeps_every_tab_and_their_recent_order() {
    let (mut browser, _fake) = ready();
    let [a, b] = ["a.example", "b.example"].map(|address| browser.open_tab(address).unwrap());
    browser.activate_tab(b);
    let recent = browser.recent_tabs();
    browser.show_no_tab();
    assert!(browser.active_tab().is_none());
    assert!(browser.split.is_none());
    assert_eq!(
        browser.tabs().iter().map(Tab::id).collect::<Vec<_>>(),
        [a, b]
    );
    assert_eq!(browser.recent_tabs(), recent);
}

#[test]
fn a_sleeping_tab_that_closes_forgets_its_kept_state() {
    let (mut browser, fake) = ready();
    browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    browser.sleep_tab(second, false, false);
    answer(&mut browser, &fake, second, true);
    sent(&fake);
    browser.close_tab(second);
    assert_eq!(sent(&fake), [Command::ForgetSleep(second)]);
}

#[test]
fn only_idle_background_tabs_doing_nothing_may_sleep() {
    let (mut browser, _fake) = ready();
    let active = browser.open_tab("example.com").unwrap();
    let quiet = browser.open_tab("example.org").unwrap();
    let playing = browser.open_tab("example.net").unwrap();
    browser.poll();
    browser.tab_mut(playing).unwrap().playing_audio = true;

    let later = Instant::now() + Duration::from_secs(60);
    let candidates = browser.sleep_candidates(later);
    let ids: Vec<_> = candidates.iter().map(|candidate| candidate.id).collect();
    assert_eq!(ids, [quiet, playing]);
    assert!(!ids.contains(&active));
    assert!(!candidates[0].busy && candidates[1].busy);
    assert!(candidates[0].idle >= Duration::from_secs(60));

    browser.sleep_tab(quiet, false, false);
    assert_eq!(browser.sleep_candidates(later).len(), 1);
}

#[test]
fn private_windows_never_sleep_tabs() {
    let (mut browser, _fake) = ready();
    browser.private = true;
    browser.open_tab("example.com").unwrap();
    browser.open_tab("example.org").unwrap();
    browser.poll();
    assert!(browser.sleep_candidates(Instant::now()).is_empty());
}

#[test]
fn a_tab_with_an_open_popup_stays_awake_until_the_popup_closes() {
    let (mut browser, _fake) = ready();
    let opener = browser.open_tab("example.com").unwrap();
    browser.open_tab("example.org").unwrap();
    browser.insert_popup(opener, 1, false);
    browser.poll();
    let busy = |browser: &Browser| {
        browser
            .sleep_candidates(Instant::now())
            .iter()
            .find(|candidate| candidate.id == opener)
            .unwrap()
            .busy
    };
    browser.activate_tab(browser.tabs()[1].id());
    assert!(busy(&browser));
    let popup = browser.tabs().last().unwrap().id();
    browser.close_tab(popup);
    assert!(!busy(&browser));
}

#[test]
fn a_muted_tab_stays_muted_after_it_sleeps_and_wakes() {
    let (mut browser, fake) = ready();
    let first = browser.open_tab("example.com").unwrap();
    let second = browser.open_tab("example.org").unwrap();
    browser.poll();
    sent(&fake);

    browser.toggle_muted(second);
    assert_eq!(sent(&fake), [view(second, ViewCommand::SetMuted(true))]);
    assert!(browser.sleep_tab(second, true, false));
    answer(&mut browser, &fake, second, true);
    sent(&fake);

    browser.activate_tab(second);
    browser.poll();
    assert!(sent(&fake).contains(&view(second, ViewCommand::SetMuted(true))));
    assert!(browser.tab(second).unwrap().muted);

    browser.toggle_muted(second);
    assert_eq!(sent(&fake), [view(second, ViewCommand::SetMuted(false))]);
    assert!(!browser.tab(second).unwrap().muted);
    assert!(!browser.tab(first).unwrap().muted);
}
