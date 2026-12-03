// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::omnibox;
use crate::omnibox::Action;
use crate::omnibox::Suggestion;
use elaris_core::bookmarks::BookmarkId;
use elaris_ui::Mods;

#[test]
fn two_suggestions_fit_a_compact_panel() {
    let mut state = AppState::new(None);
    for address in ["example.org", "example.com"] {
        state.browser.open_tab(address).unwrap();
    }
    state.open_omnibox(omnibox::Mode::New);
    assert_eq!(state.suggestions().len(), 2);
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    let elements = runtime.elements();
    let panel = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("omnibox-panel"))
        .unwrap();
    assert!(
        (150.0..=200.0).contains(&panel.target[3]),
        "{}",
        panel.target[3]
    );
}
#[test]
fn startup_omnibox_accepts_typing_and_opens_the_first_tab_on_enter() {
    let mut state = AppState::new(None);
    state.open_omnibox(omnibox::Mode::New);
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    runtime.key(KeyEvent {
        key: Key::Text("example.com".into()),
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert!(runtime.state.browser.tabs().is_empty());
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert_eq!(runtime.state.browser.tabs().len(), 1);
    assert_eq!(active_url(&runtime.state), "https://example.com");
    assert!(!runtime.state.omnibox.open);
}
#[test]
fn opens_a_domain_it_was_given() {
    let state = AppState::new(Some("example.com"));
    assert_eq!(active_url(&state), "https://example.com");
    assert_eq!(state.address_error, None);
}
#[test]
fn treats_an_ordinary_start_argument_as_a_search() {
    let state = AppState::new(Some("not an address"));
    assert_eq!(state.browser.tabs().len(), 1);
    assert_eq!(
        active_url(&state),
        "https://www.google.com/search?q=not%20an%20address"
    );
    assert_eq!(state.address_error, None);
}
#[test]
fn submitting_navigates_the_current_tab_for_urls_and_searches() {
    let mut state = AppState::new(Some("example.org"));
    state.omnibox.input.replace_text("example.com/a".to_owned());
    state.submit_omnibox();
    assert_eq!(active_url(&state), "https://example.com/a");
    assert_eq!(state.address_error, None);

    state
        .omnibox
        .input
        .replace_text("best Rust GUI framework".to_owned());
    state.submit_omnibox();
    assert_eq!(
        active_url(&state),
        "https://www.google.com/search?q=best%20Rust%20GUI%20framework"
    );
    assert_eq!(state.browser.tabs().len(), 1);
    assert_eq!(state.address_error, None);
}
#[test]
fn cmd_l_opens_with_the_current_url_selected_even_when_sidebar_is_collapsed() {
    let mut state = AppState::new(Some("example.com"));
    state.sidebar.collapsed = true;
    let mut tx = Tx::default();
    let event = KeyEvent {
        key: Key::Command('l'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    };
    assert!(crate::shortcuts::on_key(&mut state, &event, &mut tx));
    assert!(state.omnibox.open);
    assert_eq!(state.omnibox.input.text, "https://example.com");
    assert_eq!(
        (state.omnibox.input.anchor, state.omnibox.input.focus),
        (0, state.omnibox.input.text.len())
    );
    assert_eq!(active_url(&state), "https://example.com");
}
#[test]
fn escape_closes_without_changing_the_page() {
    let mut state = AppState::new(Some("example.com"));
    state.open_omnibox(omnibox::Mode::Current);
    let mut tx = Tx::default();
    assert!(omnibox_input_key(
        &mut state,
        &KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        },
        &mut tx,
    ));
    assert!(!state.omnibox.open);
    assert_eq!(active_url(&state), "https://example.com");
}
#[test]
fn choosing_a_navigation_result_reuses_the_active_tab() {
    let mut state = AppState::new(Some("example.com"));
    let active = state.browser.active_tab().unwrap().id();
    state.open_omnibox(omnibox::Mode::Current);
    state.omnibox.input.replace_text("example.org".to_owned());
    let suggestion = state.suggestions()[0].clone();
    state.choose_suggestion(suggestion, &mut Tx::default());
    assert_eq!(active_url(&state), "https://example.org");
    assert_eq!(state.browser.active_tab().unwrap().id(), active);
    assert_eq!(state.browser.tabs().len(), 1);
    assert!(!state.omnibox.open);
}
#[test]
fn choosing_a_history_result_uses_the_omnibox_tab_mode() {
    let mut state = AppState::new(Some("example.org"));
    let current = state.browser.active_tab().unwrap().id();
    let recent = Suggestion {
        section: omnibox::Section::Recent,
        title: "Example Domain".to_owned(),
        detail: "example.com".to_owned(),
        glyph: omnibox::Glyph::History,
        action: Action::VisitRecent("https://example.com/".to_owned()),
    };

    state.open_omnibox(omnibox::Mode::Current);
    state.choose_suggestion(recent.clone(), &mut Tx::default());
    assert_eq!(state.browser.active_tab().unwrap().id(), current);
    assert_eq!(active_url(&state), "https://example.com/");
    assert_eq!(state.browser.tabs().len(), 1);

    state.open_omnibox(omnibox::Mode::New);
    state.choose_suggestion(recent, &mut Tx::default());
    assert_eq!(state.browser.tabs().len(), 2);
    assert_eq!(active_url(&state), "https://example.com/");
    assert_ne!(state.browser.active_tab().unwrap().id(), current);
}
#[test]
fn new_tab_opens_empty_and_dismisses_without_creating_tabs() {
    let mut state = AppState::new(Some("example.com"));
    let mut tx = Tx::default();
    assert!(crate::shortcuts::on_key(
        &mut state,
        &KeyEvent {
            key: Key::Command('t'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        },
        &mut tx,
    ));
    for _ in 0..3 {
        assert!(state.omnibox.open);
        submit_omnibox(&mut state, &mut tx);
        state.omnibox.close();
        assert_eq!(state.browser.tabs().len(), 1);
        assert_eq!(active_url(&state), "https://example.com");
        new_tab(&mut state, &mut tx);
    }
    for (query, expected, count) in [
        ("example.org", "https://example.org", 2),
        (
            "two words",
            "https://www.google.com/search?q=two%20words",
            3,
        ),
    ] {
        new_tab(&mut state, &mut tx);
        state.omnibox.input.replace_text(query);
        submit_omnibox(&mut state, &mut tx);
        assert_eq!(state.browser.tabs().len(), count);
        assert_eq!(active_url(&state), expected);
    }
}
#[test]
fn the_status_reports_unsupported_schemes_and_new_tabs_clear_them() {
    let mut state = AppState::new(None);
    assert_eq!(state.status(), None);
    state
        .omnibox
        .input
        .replace_text("ftp://example.com".to_owned());
    state.submit_omnibox();
    assert!(state.status().is_some());
    new_tab(&mut state, &mut Tx::default());
    assert_eq!(state.status(), None);
}
#[test]
fn launcher_selects_the_current_address() {
    let mut state = AppState::new(Some("example.com"));
    open_from_launcher(&mut state, &mut Tx::default());
    assert!(state.omnibox.open);
    assert_eq!(state.omnibox.input.text, "https://example.com");
}
#[test]
fn selecting_an_open_tab_activates_it_without_opening_a_duplicate() {
    let mut state = AppState::new(Some("example.com"));
    let first = state.browser.active_tab().unwrap().id();
    let second = state.browser.open_tab("github.com").unwrap();
    state.activate(second);
    state.open_omnibox(omnibox::Mode::New);
    state.omnibox.input.replace_text("example.com");
    let tab_suggestion = state
        .suggestions()
        .iter()
        .find(|suggestion| suggestion.action == Action::SwitchTab(first))
        .unwrap()
        .clone();
    state.choose_suggestion(tab_suggestion, &mut Tx::default());
    assert_eq!(state.browser.active_tab().unwrap().id(), first);
    assert_eq!(state.browser.tabs().len(), 2);
    assert_eq!(active_url(&state), "https://example.com");
    assert!(!state.omnibox.open);
}
#[test]
fn omnibox_keys_stay_in_the_input_and_escape_restores_page_focus() {
    use elaris_ui::{Env, Runtime};

    let mut runtime = Runtime::new(
        AppState::new(Some("example.com")),
        crate::ui::view,
        (960.0, 640.0),
        Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    runtime.update(|state, tx| {
        state.open_omnibox(omnibox::Mode::New);
        tx.focus("omnibox-input", false);
    });
    runtime.frame(0.0);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some("omnibox-input"))
    );

    runtime.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert_eq!(runtime.state.omnibox.input.text, "x");
    assert_eq!(active_url(&runtime.state), "https://example.com");

    runtime.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert!(!runtime.state.omnibox.open);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some(VIEWPORT))
    );
}

#[test]
fn an_empty_new_tab_field_highlights_nothing_until_a_result_is_picked() {
    let mut state = AppState::new(Some("example.com"));
    state.browser.open_tab("example.org").unwrap();
    state.open_omnibox(omnibox::Mode::New);
    assert!(!state.suggestions().is_empty());
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    let highlighted = |runtime: &elaris_ui::Runtime<AppState>| {
        runtime
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("omnibox-result-highlight"))
    };
    assert!(!highlighted(&runtime));
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert!(runtime.state.omnibox.open);
    assert_eq!(runtime.state.browser.tabs().len(), 2);

    runtime.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
    assert!(highlighted(&runtime));
    assert_eq!(runtime.state.omnibox.selected, 0);
}

#[test]
fn typing_a_site_start_completes_it_inline_and_enter_opens_the_site() {
    let mut state = AppState::new(None);
    state
        .bookmarks()
        .add_link(BookmarkId::BAR, "YouTube", "https://www.youtube.com/", 0)
        .unwrap();
    state.open_omnibox(omnibox::Mode::New);
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    let press = |runtime: &mut elaris_ui::Runtime<AppState>, key| {
        runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        runtime.frame(0.0);
    };
    for letter in ["y", "o", "u"] {
        press(&mut runtime, Key::Text(letter.into()));
    }
    assert_eq!(runtime.state.omnibox.input.text, "youtube.com/");
    assert_eq!(runtime.state.omnibox.query(), "you");
    assert_eq!(
        runtime.state.suggestions()[0].action,
        Action::Navigate("https://www.youtube.com/".into())
    );

    // Backspace removes the completion without filling it back in.
    press(&mut runtime, Key::Backspace);
    assert_eq!(runtime.state.omnibox.input.text, "you");

    press(&mut runtime, Key::Text("t".into()));
    assert_eq!(runtime.state.omnibox.input.text, "youtube.com/");
    press(&mut runtime, Key::Enter);
    assert_eq!(active_url(&runtime.state), "https://www.youtube.com/");
    assert!(!runtime.state.omnibox.open);
}

#[test]
fn tab_and_right_accept_a_completion_and_backspace_then_edits_it() {
    let mut state = AppState::new(None);
    state
        .bookmarks()
        .add_link(BookmarkId::BAR, "YouTube", "https://www.youtube.com/", 0)
        .unwrap();
    state.open_omnibox(omnibox::Mode::New);
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    let press = |runtime: &mut elaris_ui::Runtime<AppState>, key| {
        runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        runtime.frame(0.0);
    };
    for accept in [Key::Tab, Key::Right] {
        runtime.update(|state, _| {
            state.omnibox.input.replace_text(String::new());
            state.omnibox_edited();
        });
        press(&mut runtime, Key::Text("you".into()));
        assert_eq!(runtime.state.omnibox.input.text, "youtube.com/");
        press(&mut runtime, accept.clone());
        let omnibox = &runtime.state.omnibox;
        assert_eq!(
            omnibox.scope,
            omnibox::Scope::All,
            "{accept:?} stays in All"
        );
        assert_eq!(omnibox.input.text, "youtube.com/");
        assert_eq!(omnibox.input.range(), (12, 12));
        assert_eq!(omnibox.completion(), None);
    }

    press(&mut runtime, Key::Backspace);
    assert_eq!(runtime.state.omnibox.input.text, "youtube.com");
    // The bookmarked site is still the top hit for what is left.
    press(&mut runtime, Key::Enter);
    assert_eq!(active_url(&runtime.state), "https://www.youtube.com/");
}

#[test]
fn tab_still_switches_to_bookmarks_without_a_completion() {
    let mut state = AppState::new(None);
    state.open_omnibox(omnibox::Mode::New);
    state.omnibox.input.insert("zq");
    state.omnibox_edited();
    let mut tx = elaris_ui::Tx::default();
    let tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    assert!(crate::app::omnibox_input_key(&mut state, &tab, &mut tx));
    assert_eq!(state.omnibox.scope, omnibox::Scope::Bookmarks);
}

#[test]
fn enter_after_accepting_opens_the_completed_site_as_history_has_it() {
    let mut state = AppState::new(None);
    state
        .bookmarks()
        .add_link(BookmarkId::BAR, "Router", "http://router.example/", 0)
        .unwrap();
    state.open_omnibox(omnibox::Mode::New);
    let mut runtime = elaris_ui::Runtime::new(
        state,
        crate::ui::view,
        (960.0, 640.0),
        elaris_ui::Env::new(false, 1.0),
    );
    runtime.frame(0.0);
    for key in [Key::Text("rou".into()), Key::Tab, Key::Enter] {
        runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        runtime.frame(0.0);
    }
    // Typed out, "router.example/" would open over https.
    assert_eq!(active_url(&runtime.state), "http://router.example/");
}

#[test]
fn undo_and_redo_edit_the_omnibox_text() {
    use elaris_ui::{Env, Runtime};

    let mut runtime = Runtime::new(
        AppState::new(Some("example.com")),
        crate::ui::view,
        (960.0, 640.0),
        Env::new(false, 1.0),
    );
    runtime.on_key = Some(crate::shortcuts::on_key);
    runtime.frame(0.0);
    runtime.update(|state, tx| {
        state.open_omnibox(omnibox::Mode::New);
        tx.focus("omnibox-input", false);
    });
    runtime.frame(0.0);
    let press = |runtime: &mut Runtime<AppState>, key: Key, shift: bool| {
        runtime.key(KeyEvent {
            key,
            mods: Mods {
                cmd: true,
                shift,
                ..Mods::default()
            },
        });
        runtime.frame(0.0);
    };
    for ch in ["a", "b", "c"] {
        runtime.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
    }
    runtime.frame(0.0);
    let text = |runtime: &Runtime<AppState>| runtime.state.omnibox.input.text.clone();
    assert_eq!(text(&runtime), "abc");
    press(&mut runtime, Key::Command('z'), false);
    assert_eq!(text(&runtime), "");
    press(&mut runtime, Key::Command('z'), true);
    assert_eq!(text(&runtime), "abc");
    press(&mut runtime, Key::Command('z'), false);
    // Command-Y redoes on macOS; elsewhere Control-Y does, in Rune's own text field.
    press(&mut runtime, Key::Command('y'), false);
    assert_eq!(text(&runtime), "abc");
    assert!(runtime.state.omnibox.open);
}
