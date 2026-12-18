// SPDX-License-Identifier: GPL-3.0-only

//! Opt-in CI probe for the browser's normal address and history entry points.

use crate::app::{AppState, PageNavigation};
use crate::tab::Tab;

pub(super) struct Probe {
    next: String,
    stage: u8,
}

impl Probe {
    pub(super) fn new(next: String) -> Self {
        Self { next, stage: 0 }
    }

    pub(super) fn next(&mut self, tab: &Tab) -> Option<Command> {
        if tab.loading {
            return None;
        }
        let second = tab.display_address() == Some(self.next.as_str());
        let action = match self.stage {
            0 if tab.title == "WebKit inside Elaris" => Command::Open(self.next.clone()),
            1 if second && tab.title == "WebKit next fixture" && tab.can_go_back => {
                Command::Navigate(PageNavigation::Back)
            }
            2 if !second && tab.title == "WebKit inside Elaris" && tab.can_go_forward => {
                Command::Navigate(PageNavigation::Forward)
            }
            3 if second && tab.title == "WebKit next fixture" => {
                eprintln!("ELARIS_WEBKIT_EXPERIMENT: address bar and WebKit history round trip passed");
                self.stage = 4;
                return None;
            }
            _ => return None,
        };
        self.stage += 1;
        Some(action)
    }
}

pub(super) enum Command {
    Open(String),
    Navigate(PageNavigation),
}

impl Command {
    pub(super) fn run(self, state: &mut AppState) {
        match self {
            Self::Open(address) => {
                state.open_omnibox(crate::omnibox::Mode::Current);
                state.omnibox.input.replace_text(address);
                state.submit_omnibox();
                state.omnibox.close();
            }
            Self::Navigate(action) => state.navigate_active_page(action),
        }
    }
}
