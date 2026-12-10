// SPDX-License-Identifier: GPL-3.0-only

use elaris::ladybird::{Crash, Edit, MouseKind, PageDialog, PageDialogKind};
use elaris_core::zapper::ElementTree;
use elaris_ui::{Key, KeyEvent, Mods, PointerButton};

use super::*;
use crate::browser::{Polled, ZapperOutcome, ZapperView};
use crate::engine::{TabUpdate, Update, ZapperCommand, ZapperUpdate};

const RULE: &str = "example.com###ad";

fn zapper(id: TabId, command: ZapperCommand) -> Command {
    view(id, ViewCommand::Zapper(command))
}

/// `html > body > #wrap > #ad`, with node IDs 1 to 4, read for the element at `target`.
fn tree(target: usize) -> Option<Box<ElementTree>> {
    parse(&format!(
        r#"{{"target":{target},"elements":[[1,-1,"html",{{}}],[2,0,"body",{{}}],
        [3,1,"div",{{"id":"wrap"}}],[4,2,"div",{{"id":"ad"}}]]}}"#
    ))
}

fn parse(json: &str) -> Option<Box<ElementTree>> {
    Some(Box::new(ElementTree::parse(json).expect("valid tree")))
}

fn answer(browser: &mut Browser, fake: &FakeEngine, id: TabId, update: ZapperUpdate) -> Polled {
    fake.updates.send(Update::Zapper(id, update)).unwrap();
    browser.poll()
}

fn pointer(browser: &mut Browser, id: TabId, kind: MouseKind, button: PointerButton) {
    browser.drag_page(id, kind, [10.0, 20.0], button, Mods::default(), 1);
}

fn press(browser: &mut Browser, pressed: bool) -> bool {
    let key = KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::default(),
    };
    browser.key(&key, pressed, false, None)
}

fn tell(browser: &mut Browser, fake: &FakeEngine, id: TabId, update: TabUpdate) {
    fake.updates.send(Update::Tab(id, update)).unwrap();
    browser.poll();
}

fn load(browser: &mut Browser, fake: &FakeEngine, id: TabId, url: &str) {
    tell(
        browser,
        fake,
        id,
        TabUpdate::NavigationCommitted(url.into()),
    );
}

/// A window, private or not, with an element being chosen on `https://example.com/`.
fn pointing(private: bool) -> (Browser, FakeEngine, TabId) {
    let (mut browser, fake) = ready();
    if private {
        browser.enter_private_mode();
    }
    let id = browser.open_tab("https://example.com/").unwrap();
    browser.poll();
    load(&mut browser, &fake, id, "https://example.com/");
    sent(&fake);
    browser.start_zapper().unwrap();
    assert!(sent(&fake).contains(&zapper(id, ZapperCommand::Start)));
    (browser, fake, id)
}

/// As [`pointing`], after a click on `#ad`.
fn chosen(private: bool) -> (Browser, FakeEngine, TabId) {
    let (mut browser, fake, id) = pointing(private);
    pointer(&mut browser, id, MouseKind::Down, PointerButton::Primary);
    pointer(&mut browser, id, MouseKind::Up, PointerButton::Primary);
    answer(&mut browser, &fake, id, ZapperUpdate::Picked(4));
    assert_eq!(
        sent(&fake),
        [
            zapper(id, ZapperCommand::Pick([10, 20])),
            zapper(
                id,
                ZapperCommand::Read {
                    node: 4,
                    request_id: 1
                }
            ),
        ]
    );
    answer(&mut browser, &fake, id, ZapperUpdate::Elements(1, tree(3)));
    assert_eq!(sent(&fake), [zapper(id, ZapperCommand::Highlight(4))]);
    (browser, fake, id)
}

/// The page is out of picking mode and gets clicks and keys again.
fn assert_input_is_back(browser: &mut Browser, fake: &FakeEngine, id: TabId) {
    assert!(!browser.zapping(id));
    sent(fake);
    pointer(browser, id, MouseKind::Down, PointerButton::Primary);
    pointer(browser, id, MouseKind::Up, PointerButton::Primary);
    press(browser, true);
    let commands = sent(fake);
    let count = |matches: fn(&ViewCommand) -> bool| {
        commands
            .iter()
            .filter(|command| matches!(command, Command::View(to, command) if *to == id && matches(command)))
            .count()
    };
    assert_eq!(count(|command| matches!(command, ViewCommand::Mouse(_))), 2);
    assert_eq!(count(|command| matches!(command, ViewCommand::Key(_))), 1);
}

#[test]
fn a_confirmed_element_becomes_a_rule_for_the_tabs_own_site() {
    let (mut browser, fake, id) = chosen(false);
    assert_eq!(
        browser.zapper_view(),
        Some(ZapperView::Chosen {
            label: "div#ad".into(),
            wider: true,
            narrower: false,
            busy: false,
        })
    );
    browser.zap();
    // A second press while the page is read again does nothing.
    browser.zap();
    assert_eq!(
        sent(&fake),
        [zapper(
            id,
            ZapperCommand::Read {
                node: 4,
                request_id: 2
            }
        )]
    );
    let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(3)));
    assert_eq!(polled.zapper, [ZapperOutcome::Save(RULE.into())]);
    assert_eq!(sent(&fake), [zapper(id, ZapperCommand::Stop)]);
    browser.zap_saved();
    assert_eq!(browser.zapper_view(), Some(ZapperView::Hidden));
    assert_input_is_back(&mut browser, &fake, id);

    assert_eq!(browser.undo_zap().as_deref(), Some(RULE));
    assert_eq!(browser.undo_zap(), None);
    assert_eq!(browser.zapper_view(), None);
}

#[test]
fn the_choice_widens_and_narrows_but_never_reaches_the_whole_page() {
    let (mut browser, fake, id) = chosen(false);
    browser.zap_narrower();
    assert!(sent(&fake).is_empty());
    browser.zap_wider();
    assert_eq!(sent(&fake), [zapper(id, ZapperCommand::Highlight(3))]);
    browser.zap_wider();
    assert!(sent(&fake).is_empty(), "body can't be hidden");
    browser.zap_narrower();
    assert_eq!(sent(&fake), [zapper(id, ZapperCommand::Highlight(4))]);
    browser.zap_wider();
    browser.zap();
    sent(&fake);
    let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(2)));
    assert_eq!(
        polled.zapper,
        [ZapperOutcome::Save("example.com###wrap".into())]
    );
}

#[test]
fn the_page_cannot_choose_or_confirm() {
    let (mut browser, fake) = ready();
    let id = browser.open_tab("https://example.com/").unwrap();
    load(&mut browser, &fake, id, "https://example.com/");
    sent(&fake);
    for update in [
        ZapperUpdate::Picked(4),
        ZapperUpdate::Elements(1, tree(3)),
        ZapperUpdate::PrivateRule(RULE.into(), Ok(())),
    ] {
        let polled = answer(&mut browser, &fake, id, update);
        assert!(polled.zapper.is_empty());
        assert_eq!(browser.zapper_view(), None);
    }
    assert!(sent(&fake).is_empty());

    // Picking, but the user has not clicked.
    let (mut browser, fake, id) = pointing(false);
    for update in [ZapperUpdate::Picked(4), ZapperUpdate::Elements(0, tree(3))] {
        answer(&mut browser, &fake, id, update);
    }
    assert!(sent(&fake).is_empty());
    assert_eq!(browser.zapper_view(), Some(ZapperView::Pointing));

    // Chosen, but not confirmed: more answers, old answers and other tabs' answers.
    let (mut browser, fake, id) = chosen(false);
    let other = TabId::next();
    for (from, update) in [
        (id, ZapperUpdate::Picked(3)),
        (id, ZapperUpdate::Elements(1, tree(2))),
        (id, ZapperUpdate::Elements(2, tree(2))),
        (other, ZapperUpdate::Picked(3)),
    ] {
        let polled = answer(&mut browser, &fake, from, update);
        assert!(polled.zapper.is_empty());
    }
    browser.zap();
    let polled = answer(
        &mut browser,
        &fake,
        other,
        ZapperUpdate::Elements(2, tree(3)),
    );
    assert!(polled.zapper.is_empty());
    assert!(browser.zapping(id));
}

#[test]
fn nothing_is_saved_if_the_page_changed_before_the_confirm() {
    let twins = parse(
        r#"{"target":3,"elements":[[1,-1,"html",{}],[2,0,"body",{}],
        [3,1,"div",{"id":"ad"}],[4,1,"div",{"id":"ad"}]]}"#,
    );
    let renamed = parse(
        r#"{"target":2,"elements":[[1,-1,"html",{}],[2,0,"body",{}],
        [4,1,"div",{"id":"content"}]]}"#,
    );
    let other_node = tree(2);
    for fresh in [None, twins, renamed, other_node] {
        let (mut browser, fake, id) = chosen(false);
        browser.zap();
        let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, fresh));
        assert!(matches!(polled.zapper[..], [ZapperOutcome::Message(_)]));
        assert_eq!(browser.zapper_view(), None);
        assert!(sent(&fake).contains(&zapper(id, ZapperCommand::Stop)));
        assert_input_is_back(&mut browser, &fake, id);
    }
}

#[test]
fn an_element_that_cannot_be_hidden_leaves_the_user_pointing() {
    for tree in [tree(1), None] {
        let (mut browser, fake, id) = pointing(false);
        pointer(&mut browser, id, MouseKind::Down, PointerButton::Primary);
        answer(&mut browser, &fake, id, ZapperUpdate::Picked(2));
        let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(1, tree));
        assert!(matches!(polled.zapper[..], [ZapperOutcome::Message(_)]));
        assert_eq!(browser.zapper_view(), Some(ZapperView::Pointing));
    }
}

#[test]
fn the_page_gets_no_input_while_an_element_is_chosen() {
    let (mut browser, fake, id) = pointing(false);
    browser.hover_page(id, MouseKind::Move, [5.0, 6.0], Mods::default());
    assert_eq!(sent(&fake), [zapper(id, ZapperCommand::Hover([5, 6]))]);
    for button in [PointerButton::Secondary, PointerButton::Middle] {
        pointer(&mut browser, id, MouseKind::Down, button);
        pointer(&mut browser, id, MouseKind::Up, button);
    }
    assert!(!press(&mut browser, true));
    browser.send(id, ViewCommand::Edit(Edit::Commit("typed".into())));
    assert!(sent(&fake).is_empty());
}

#[test]
fn a_button_held_at_the_start_is_released_first() {
    let (mut browser, fake) = ready();
    let id = browser.open_tab("https://example.com/").unwrap();
    load(&mut browser, &fake, id, "https://example.com/");
    pointer(&mut browser, id, MouseKind::Down, PointerButton::Primary);
    press(&mut browser, true);
    sent(&fake);
    browser.start_zapper().unwrap();
    let commands = sent(&fake);
    let start = zapper(id, ZapperCommand::Start);
    let started = commands.iter().position(|command| *command == start);
    let released = commands
        .iter()
        .position(|command| matches!(command, Command::View(_, ViewCommand::Mouse(event)) if event.kind == MouseKind::Cancel));
    assert!(released.is_some() && released < started, "{commands:?}");
    // The real release arrives later and must not be read as a choice.
    pointer(&mut browser, id, MouseKind::Up, PointerButton::Primary);
    assert!(sent(&fake).is_empty());
    press(&mut browser, false);
    assert!(matches!(
        sent(&fake)[..],
        [Command::View(_, ViewCommand::Key(_))]
    ));
}

#[test]
fn every_way_out_gives_the_page_its_input_back() {
    type Exit = fn(&mut Browser, &FakeEngine, TabId);
    let exits: [(&str, Exit); 6] = [
        ("cancel", |browser, _, _| {
            assert!(browser.end_zapper());
        }),
        ("navigation", |browser, fake, id| {
            load(browser, fake, id, "https://example.com/next");
        }),
        ("engine failure", |browser, fake, id| {
            let polled = answer(browser, fake, id, ZapperUpdate::Failed);
            assert!(matches!(polled.zapper[..], [ZapperOutcome::Message(_)]));
        }),
        ("another tab", |browser, _, id| {
            let other = browser.open_tab("https://other.example/").unwrap();
            browser.activate_tab(other);
            browser.poll();
            browser.activate_tab(id);
            browser.poll();
        }),
        ("crash", |browser, fake, id| {
            tell(
                browser,
                fake,
                id,
                TabUpdate::Crashed(Some(Crash {
                    url: "https://example.com/".into(),
                    out_of_memory: false,
                })),
            );
            browser.tab_mut(id).unwrap().crash = None;
        }),
        ("dialog", |browser, fake, id| {
            tell(
                browser,
                fake,
                id,
                TabUpdate::PageDialog(Some(PageDialog {
                    request_id: 1,
                    kind: PageDialogKind::Alert,
                    message: String::new(),
                    default_text: String::new(),
                })),
            );
            browser.tab_mut(id).unwrap().page_dialog = None;
        }),
    ];
    for (name, exit) in exits {
        for stage in 0..3 {
            let (mut browser, fake, id) = if stage == 0 {
                pointing(false)
            } else {
                chosen(false)
            };
            if stage == 2 {
                browser.zap();
            }
            sent(&fake);
            exit(&mut browser, &fake, id);
            assert!(
                sent(&fake).contains(&zapper(id, ZapperCommand::Stop)),
                "{name}, stage {stage}"
            );
            // The answer to the read arrives after all.
            let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(3)));
            assert!(polled.zapper.is_empty(), "{name}, stage {stage}");
            assert_input_is_back(&mut browser, &fake, id);
        }
    }
}

#[test]
fn closing_the_tab_or_losing_the_engine_ends_it() {
    let (mut browser, fake, id) = chosen(false);
    browser.close_tab(id);
    browser.poll();
    assert!(!browser.zapper_picking());
    drop(fake);

    let (mut browser, _fake, _) = chosen(false);
    browser.engine.as_ref().unwrap().fake_restart();
    browser.poll();
    assert!(!browser.zapper_picking());
}

#[test]
fn a_lost_answer_never_locks_the_picker() {
    let (mut browser, fake, id) = pointing(false);
    pointer(&mut browser, id, MouseKind::Down, PointerButton::Primary);
    answer(&mut browser, &fake, id, ZapperUpdate::Picked(4));
    pointer(&mut browser, id, MouseKind::Down, PointerButton::Primary);
    answer(&mut browser, &fake, id, ZapperUpdate::Picked(3));
    answer(&mut browser, &fake, id, ZapperUpdate::Elements(1, tree(3)));
    assert_eq!(browser.zapper_view(), Some(ZapperView::Pointing));
    answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(2)));
    assert!(matches!(
        browser.zapper_view(),
        Some(ZapperView::Chosen { .. })
    ));
}

#[test]
fn only_live_web_pages_can_be_changed() {
    let mut browser = Browser::default();
    browser.open_tab("https://example.com/").unwrap();
    assert!(browser.start_zapper().is_err(), "no engine");

    let (mut browser, fake) = ready();
    let id = browser.open_tab("https://example.com/").unwrap();
    assert!(browser.start_zapper().is_err(), "nothing loaded yet");
    load(&mut browser, &fake, id, "file:///tmp/page.html");
    assert!(browser.start_zapper().is_err(), "no site to save it for");
    load(&mut browser, &fake, id, "https://example.com/");
    browser.tab_mut(id).unwrap().asleep = true;
    assert!(browser.start_zapper().is_err(), "asleep");
    browser.tab_mut(id).unwrap().asleep = false;
    assert!(browser.start_zapper().is_ok());
}

#[test]
fn private_rules_go_to_the_engine_and_never_to_the_app() {
    let (mut browser, fake, id) = chosen(true);
    browser.zap();
    sent(&fake);
    let polled = answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(3)));
    assert!(polled.zapper.is_empty());
    assert_eq!(
        sent(&fake),
        [
            zapper(id, ZapperCommand::Stop),
            Command::PrivateHideRule(id, RULE.into(), true),
        ]
    );
    assert_eq!(browser.zapper_view(), None, "not hidden until it is");
    answer(
        &mut browser,
        &fake,
        id,
        ZapperUpdate::PrivateRule(RULE.into(), Ok(())),
    );
    assert_eq!(browser.zapper_view(), Some(ZapperView::Hidden));
    assert_eq!(browser.undo_zap(), None);
    assert_eq!(
        sent(&fake),
        [Command::PrivateHideRule(id, RULE.into(), false)]
    );
}

#[test]
fn a_private_rule_that_fails_is_reported() {
    let (mut browser, fake, id) = chosen(true);
    browser.zap();
    answer(&mut browser, &fake, id, ZapperUpdate::Elements(2, tree(3)));
    let polled = answer(
        &mut browser,
        &fake,
        id,
        ZapperUpdate::PrivateRule(RULE.into(), Err("failed".into())),
    );
    assert!(matches!(polled.zapper[..], [ZapperOutcome::Message(_)]));
    assert_eq!(browser.zapper_view(), None);
    assert_input_is_back(&mut browser, &fake, id);
}
