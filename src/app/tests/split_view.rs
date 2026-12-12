// SPDX-License-Identifier: GPL-3.0-only

use elaris_ui::{Env, Runtime};

use super::*;
use crate::browser::split::Split;
use crate::engine::{Command, Engine, FakeEngine, Update};
use crate::tab::{TabId, TabSection};
use crate::ui::viewport::page_focus_key;

/// Pinned A and B split together, beside regular C and D, with C showing alone.
fn pinned_split_and_regular_tabs() -> (AppState, [TabId; 4]) {
    let mut state = AppState::new(Some("a.example"));
    let a = state.browser.active_tab().unwrap().id();
    let b = state.browser.open_tab("b.example").unwrap();
    let c = state.browser.open_tab("c.example").unwrap();
    let d = state.browser.open_tab("d.example").unwrap();
    for (index, tab) in [a, b].into_iter().enumerate() {
        state
            .browser
            .move_tab_to(tab, TabSection::Pinned, index)
            .unwrap();
    }
    state.activate(a);
    state.place_split_tab(b, 1);
    state.activate(c);
    (state, [a, b, c, d])
}

#[test]
fn closing_other_tabs_keeps_a_split_of_pinned_tabs() {
    for shown in [false, true] {
        let (mut state, [a, b, c, d]) = pinned_split_and_regular_tabs();
        if shown {
            state.activate(a);
            assert_eq!(state.browser.visible_tabs(), [Some(a), Some(b)]);
        }

        state.close_others(c);

        assert!(state.browser.tab(d).is_none());
        assert_eq!(state.browser.active_tab().unwrap().id(), c);
        assert!(state.browser.displayed_split().is_none());
        state.activate(a);
        assert_eq!(
            state.browser.visible_tabs(),
            [Some(a), Some(b)],
            "shown: {shown}"
        );
    }
}

fn focused(runtime: &Runtime<AppState>) -> Option<String> {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.focused)
        .and_then(|element| element.key)
}

/// Panes A, B and C on screen with C's page holding keyboard focus.
fn three_panes_with_last_focused(
    engine: bool,
) -> (Runtime<AppState>, Option<FakeEngine>, [TabId; 3]) {
    let mut state = AppState::new(Some("a.example"));
    let a = state.browser.active_tab().unwrap().id();
    let b = state.browser.open_tab("b.example").unwrap();
    let c = state.browser.open_tab("c.example").unwrap();
    for id in [a, b, c] {
        state.browser.tab_mut(id).unwrap().engine.pending_load = None;
    }
    let fake = engine.then(|| {
        let (engine, fake) = Engine::fake();
        state.browser.connect(engine);
        fake
    });
    state.browser.split_view_limit = 3;
    state.settings.split_view_limit = 3;
    state.browser.split = Split::of(&[a, b, c], 0.5);
    state.activate(c);
    let mut runtime = Runtime::new(
        state,
        crate::ui::view,
        (1280.0, 800.0),
        Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    runtime.update(|state, tx| tx.focus(page_focus_key(&state.browser), false));
    runtime.frame(1.0 / 60.0);
    assert_eq!(focused(&runtime).as_deref(), Some("split-page-2"));
    if let Some(fake) = &fake {
        fake.commands.try_iter().count();
    }
    (runtime, fake, [a, b, c])
}

#[test]
fn the_focused_page_keeps_focus_when_an_approved_close_moves_its_pane() {
    for page_focused in [true, false] {
        close_first_pane(page_focused);
    }
}

fn close_first_pane(page_focused: bool) {
    let (mut runtime, fake, [a, b, c]) = three_panes_with_last_focused(true);
    let fake = fake.unwrap();
    if !page_focused {
        runtime.update(|_, tx| tx.focus("omnibox-launcher", false));
        runtime.frame(1.5 / 60.0);
    }

    runtime.update(|state, _| state.close_now(a));
    assert!(
        fake.commands
            .try_iter()
            .any(|command| command == Command::PreflightClose(a))
    );
    fake.updates.send(Update::CloseDecision(a, true)).unwrap();
    runtime.update(|state, tx| {
        let polled = state.browser.poll();
        state.poll_tab_close(&polled, tx);
    });
    runtime.frame(2.0 / 60.0);

    assert_eq!(runtime.state.browser.visible_tabs(), [Some(b), Some(c)]);
    assert_eq!(runtime.state.browser.active_tab().unwrap().id(), c);
    let expected = if page_focused {
        "right-page-viewport"
    } else {
        "omnibox-launcher"
    };
    assert_eq!(focused(&runtime).as_deref(), Some(expected));
}

#[test]
fn a_config_reload_trimming_the_split_keeps_focus_on_the_page() {
    for page_focused in [true, false] {
        let (mut runtime, _, [a, b, c]) = three_panes_with_last_focused(false);
        if !page_focused {
            runtime.update(|_, tx| tx.focus("omnibox-launcher", false));
            runtime.frame(1.5 / 60.0);
        }

        runtime.update(|state, tx| {
            state.apply_config_load(
                elaris_core::config::parse("[split_view]\nmax_panes = 2").unwrap(),
                tx,
            );
        });
        runtime.frame(2.0 / 60.0);

        assert_eq!(runtime.state.browser.active_tab().unwrap().id(), c);
        assert!(runtime.state.browser.displayed_split().is_none());
        assert_eq!(runtime.state.browser.split_members(a), [a, b]);
        let expected = if page_focused {
            crate::ui::VIEWPORT
        } else {
            "omnibox-launcher"
        };
        assert_eq!(focused(&runtime).as_deref(), Some(expected));
    }
}
