// SPDX-License-Identifier: GPL-3.0-only

//! Experimental WebExtensions in the browser, off unless `ELARIS_EXPERIMENTAL_EXTENSIONS` is set.
//!
//! * [`state`] is what `chrome.tabs` and `chrome.windows` see of the browser's windows and tabs, shared between the
//!   window threads and the engine thread.

pub(crate) mod state;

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
}

/// The window's tabs are no longer there to be asked about.
pub(crate) fn window_closed(window: u64) {
    if enabled() {
        state::retire(window);
    }
}

/// The window now has the user's focus.
pub(crate) fn window_focused(window: u64) {
    if enabled() {
        state::set_focused(Some(window));
    }
}
