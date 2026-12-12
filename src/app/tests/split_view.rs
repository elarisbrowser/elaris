// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::tab::{TabId, TabSection};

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
