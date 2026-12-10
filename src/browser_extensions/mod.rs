// SPDX-License-Identifier: GPL-3.0-only

//! Experimental WebExtensions in the browser, off unless `ELARIS_EXPERIMENTAL_EXTENSIONS` is set.
//!
//! * [`state`] is what `chrome.tabs` and `chrome.windows` see of the browser's windows and tabs, shared between the
//!   window threads and the engine thread.

pub(crate) mod action;
pub(crate) mod popover;
pub(crate) mod state;

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Whether extensions are on. Read from the environment directly: a release build must honour it too.
pub(crate) fn enabled() -> bool {
    std::env::var_os("ELARIS_EXPERIMENTAL_EXTENSIONS")
        .is_some_and(|value| !value.is_empty() && value != "0")
}

/// Once per window poll: does what extensions asked of this window, then tells them how its tabs now are.
pub(crate) fn poll_window(window: u64, browser: &mut crate::browser::Browser) {
    if !enabled() {
        return;
    }
    browser.apply_extension_actions(window);
    browser.publish_to_extensions(window);
    if let Some(event) = state::poll_focus_loss() {
        browser.extension_browser_event(event);
    }
}

/// The window's tabs are no longer there to be asked about.
pub(crate) fn window_closed(window: u64, browser: &crate::browser::Browser) {
    popover::dismiss_for_window(window);
    popover::unregister(window);
    if enabled() {
        let retired = state::retire(window);
        if let Some(snapshot) = retired.snapshot {
            for tab in snapshot.tabs {
                browser.extension_browser_event(
                    elaris_extensions::browser::BrowserEvent::TabsRemoved {
                        tab_id: tab.id,
                        window_id: window,
                        is_window_closing: true,
                        private: tab.private,
                    },
                );
            }
        }
        if let Some(event) = retired.focus_event {
            browser.extension_browser_event(event);
        }
    }
}

/// The window now has the user's focus.
pub(crate) fn window_focused(
    window: u64,
    private: bool,
) -> Option<elaris_extensions::browser::BrowserEvent> {
    if enabled() {
        return state::focused_event(Some(window), private);
    }
    None
}

/// Records a possible transition to no focused browser window; a later focus gain cancels it.
pub(crate) fn window_blurred(window: u64) {
    if enabled() {
        state::window_blurred(window);
    }
}
