// SPDX-License-Identifier: GPL-3.0-only

//! Coordinates a quit across every window, so each page can confirm it may unload first.

use elaris_ui::Tx;
use objc2_app_kit_02::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle};
use objc2_foundation_02::{MainThreadMarker, NSString};

use super::{APP_HANDLES, OPEN_TAB_COUNTS, QUIT_CONFIRMED, QUIT_PENDING};

/// Rune's quit guard: a quit from the menu, the Dock or the system waits for every window's
/// pages to agree to unload, then quits from the last approval.
pub(super) fn quit_guard() -> bool {
    if QUIT_CONFIRMED.with(|confirmed| confirmed.replace(false)) {
        return true;
    }
    let handles: Vec<_> = APP_HANDLES.with(|handles| handles.borrow().values().cloned().collect());
    if handles.is_empty() {
        return true;
    }
    let has_open_tabs =
        OPEN_TAB_COUNTS.with(|counts| counts.borrow().values().any(|count| *count > 0));
    if !has_open_tabs || !crate::app::quit_confirmation_enabled() {
        return true;
    }
    if QUIT_PENDING.with(|pending| pending.borrow().is_some()) {
        return false;
    }
    if !confirm_quit() {
        return false;
    }
    QUIT_CONFIRMED.with(|confirmed| confirmed.set(true));
    let started = QUIT_PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        if pending.is_some() {
            return false;
        }
        *pending = Some(APP_HANDLES.with(|handles| handles.borrow().keys().copied().collect()));
        true
    });
    if started {
        for handle in handles {
            handle.update(|state, tx| state.request_quit_close(tx));
        }
    }
    false
}

fn confirm_quit() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return true;
    };
    // SAFETY: this runs from AppKit's quit callback on the main thread.
    let alert = unsafe { NSAlert::new(mtm) };
    unsafe {
        alert.setMessageText(&NSString::from_str("Quit Elaris?"));
        alert.setInformativeText(&NSString::from_str(
            "Your tabs will be here when you come back.",
        ));
        alert.setAlertStyle(NSAlertStyle::Informational);
        let quit = alert.addButtonWithTitle(&NSString::from_str("Quit"));
        // Make Return activate Quit, matching the keyboard default in the Linux dialog.
        quit.setKeyEquivalent(&NSString::from_str("\r"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }
}

/// Records one window's approval and quits once every window has approved.
pub(crate) fn quit_window_approved(id: u64, tx: &mut Tx) {
    let finished = QUIT_PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        let Some(windows) = pending.as_mut() else {
            return false;
        };
        windows.remove(&id);
        let finished = windows.is_empty();
        if finished {
            *pending = None;
        }
        finished
    });
    if finished {
        tx.quit();
    }
}

/// A page kept its window open, so the whole quit is abandoned.
pub(crate) fn quit_cancelled() {
    QUIT_PENDING.with(|pending| *pending.borrow_mut() = None);
    QUIT_CONFIRMED.with(|confirmed| confirmed.set(false));
}
