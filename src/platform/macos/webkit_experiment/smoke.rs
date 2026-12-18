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

    pub(super) fn next(
        &mut self,
        tab: &Tab,
        omnibox_open: bool,
        underlay_ready: bool,
    ) -> Option<Command> {
        if tab.loading {
            return None;
        }
        let second = tab.display_address() == Some(self.next.as_str());
        let action = match self.stage {
            0 if underlay_ready && tab.title == "WebKit inside Elaris" => Command::ShowAddress,
            1 if omnibox_open => {
                eprintln!("ELARIS_WEBKIT_EXPERIMENT: WebKit stays mounted under the address overlay");
                Command::Open(self.next.clone())
            }
            2 if second && tab.title == "WebKit next fixture" && tab.can_go_back => {
                Command::Navigate(PageNavigation::Back)
            }
            3 if !second && tab.title == "WebKit inside Elaris" && tab.can_go_forward => {
                Command::Navigate(PageNavigation::Forward)
            }
            4 if second && tab.title == "WebKit next fixture" => {
                eprintln!("ELARIS_WEBKIT_EXPERIMENT: address bar and WebKit history round trip passed");
                self.stage = 5;
                return None;
            }
            _ => return None,
        };
        self.stage += 1;
        Some(action)
    }
}

pub(super) enum Command {
    ShowAddress,
    Open(String),
    Navigate(PageNavigation),
}

impl Command {
    pub(super) fn run(self, state: &mut AppState) {
        match self {
            Self::ShowAddress => state.open_omnibox(crate::omnibox::Mode::Current),
            Self::Open(address) => {
                state.omnibox.input.replace_text(address);
                state.submit_omnibox();
                state.omnibox.close();
            }
            Self::Navigate(action) => state.navigate_active_page(action),
        }
    }
}
