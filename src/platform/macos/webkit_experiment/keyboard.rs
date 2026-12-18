// SPDX-License-Identifier: GPL-3.0-only

//! Window-local keyboard routing for the opt-in WebKit preview.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2_05::rc::Retained;
use objc2_05::runtime::{AnyObject, Sel};
use objc2_05::{class, msg_send, msg_send_id, sel};
use objc2_app_kit_02::{
    NSApplication, NSEvent, NSEventMask, NSEventModifierFlags as Mods, NSEventType, NSView, NSWindow,
};
use objc2_foundation_02::{MainThreadMarker, NSPoint};

use super::EXPERIMENT;
use crate::shortcuts::Shortcut;

pub(super) struct Monitor(Retained<AnyObject>);

impl Monitor {
    pub(super) fn install(owner: u64) -> Option<Self> {
        let block = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit keeps the event alive for this main-thread callback.
            let native = unsafe { event.as_ref() };
            if unsafe { native.r#type() } == NSEventType::LeftMouseDown {
                activate_clicked_pane(owner, native);
                return event.as_ptr();
            }
            if handle(owner, native) {
                std::ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        // SAFETY: Local monitors run on the main thread; Drop removes this monitor.
        let token = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::KeyDown | NSEventMask::LeftMouseDown,
                &block,
            )
        }?;
        eprintln!("ELARIS_WEBKIT_EXPERIMENT: window-local keyboard routing installed");
        Some(Self(token))
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: The WebKit host is only created and destroyed on AppKit's main thread.
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}

fn owns_focus(window: &NSWindow, container: &NSView) -> bool {
    let Some(responder) = window.firstResponder() else {
        return false;
    };
    // SAFETY: Only NSView responds to isDescendantOf:. WebKit's editor is a view
    // below the container, rather than necessarily the WKWebView itself.
    unsafe {
        let is_view: bool = msg_send![&*responder, isKindOfClass: class!(NSView)];
        is_view && {
            let descendant: bool = msg_send![&*responder, isDescendantOf: container];
            descendant
        }
    }
}

pub(super) fn return_focus(container: &NSView) {
    // SAFETY: Read the window and parent of this retained AppKit view on the main thread.
    let (window, parent): (Option<Retained<NSWindow>>, Option<Retained<NSView>>) =
        unsafe { (msg_send_id![container, window], msg_send_id![container, superview]) };
    if let Some(window) = window.filter(|window| owns_focus(window, container)) {
        if let Some(parent) = parent.filter(|parent| unsafe { parent.acceptsFirstResponder() }) {
            window.makeFirstResponder(Some(&parent));
        } else {
            window.makeFirstResponder(None);
        }
    }
}

fn activate_clicked_pane(owner: u64, event: &NSEvent) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: The monitor only calls this for live mouse-down events.
    let Some(window) = (unsafe { event.window(mtm) }) else {
        return;
    };
    let tab = EXPERIMENT.with_borrow(|slot| {
        let experiment = slot.as_ref().filter(|experiment| experiment.owner == owner)?;
        let host = experiment.host.as_ref().filter(|host| host.frame.is_some())?;
        // SAFETY: AppKit keeps the retained container and its event window alive.
        let owner_window: Option<Retained<NSWindow>> =
            unsafe { msg_send_id![&*host.container, window] };
        if !owner_window.is_some_and(|other| std::ptr::eq(&*window, &*other)) {
            return None;
        }
        let point = unsafe { event.locationInWindow() };
        let local: NSPoint = unsafe {
            msg_send![&*host.container, convertPoint: point, fromView: std::ptr::null::<NSView>()]
        };
        let bounds = host.container.bounds();
        let left = bounds.origin.x;
        let top = bounds.origin.y;
        (local.x >= left
            && local.y >= top
            && local.x < left + bounds.size.width
            && local.y < top + bounds.size.height)
            .then_some(experiment.tab)
    });
    if let Some(tab) = tab {
        super::super::menu::activate_webkit_pane(owner, tab);
    }
}

fn handle(owner: u64, event: &NSEvent) -> bool {
    // SAFETY: Only key-down events reach this monitor.
    let mods = unsafe { event.modifierFlags() };
    if !mods.contains(Mods::NSEventModifierFlagCommand)
        || mods.contains(Mods::NSEventModifierFlagControl)
    {
        return false;
    }
    // Match the exact window and responder subtree. Do not intercept keys in
    // Elaris chrome, other tabs, other windows, or when the native view is hidden.
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(event_window) = (unsafe { event.window(mtm) }) else {
        return false;
    };
    let focused = EXPERIMENT.with_borrow(|slot| {
        slot.as_ref()
            .filter(|experiment| experiment.owner == owner)
            .and_then(|experiment| experiment.host.as_ref())
            .is_some_and(|host| {
                host.frame.is_some() && owns_focus(&event_window, &host.container)
            })
    });
    if !focused {
        return false;
    }
    let Some(text) = (unsafe { event.charactersIgnoringModifiers() }) else {
        return false;
    };
    let text = text.to_string();
    let mut chars = text.chars();
    let (Some(key), None) = (chars.next(), chars.next()) else {
        return false;
    };
    let shift = mods.contains(Mods::NSEventModifierFlagShift);
    let option = mods.contains(Mods::NSEventModifierFlagOption);
    match route(key, shift, option) {
        Some(Route::Edit(selector)) => {
            // Resolve the native editing action now, while the web editor owns
            // first responder, rather than queuing it through the browser.
            unsafe { NSApplication::sharedApplication(mtm).sendAction_to_from(selector, None, None) }
        }
        Some(Route::Browser(shortcut)) => {
            // SAFETY: isARepeat applies to key-down events.
            let repeat = unsafe { event.isARepeat() };
            super::super::menu::dispatch_webkit_shortcut(owner, shortcut, repeat)
        }
        None => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Edit(Sel),
    Browser(Shortcut),
}

fn route(key: char, shift: bool, option: bool) -> Option<Route> {
    let key = key.to_ascii_lowercase();
    if !option {
        let edit = match (key, shift) {
            ('a', false) => Some(sel!(selectAll:)),
            ('c', false) => Some(sel!(copy:)),
            ('x', false) => Some(sel!(cut:)),
            ('v', false) => Some(sel!(paste:)),
            ('z', false) => Some(sel!(undo:)),
            ('z', true) => Some(sel!(redo:)),
            _ => None,
        };
        if let Some(edit) = edit {
            return Some(Route::Edit(edit));
        }
    }
    let shortcut = elaris_commands::shortcut(elaris_commands::typed_chord(key, shift, option))?;
    // Only browser chrome commands belong here. Ladybird-dependent page
    // actions such as Find and View Source still need a WebKit adapter.
    matches!(
        shortcut,
        Shortcut::FocusOmnibox
            | Shortcut::NewTab
            | Shortcut::Close
            | Shortcut::ClosePinnedTab
            | Shortcut::ReopenClosedTab
            | Shortcut::NextTab
            | Shortcut::PreviousTab
            | Shortcut::ToggleSidebar
            | Shortcut::OpenSettings
            | Shortcut::Back
            | Shortcut::Forward
            | Shortcut::Reload
            | Shortcut::ReloadBypassingCache
    )
    .then_some(Route::Browser(shortcut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_stays_in_the_native_responder_chain() {
        for (key, shift, action) in [
            ('a', false, sel!(selectAll:)),
            ('c', false, sel!(copy:)),
            ('x', false, sel!(cut:)),
            ('v', false, sel!(paste:)),
            ('z', false, sel!(undo:)),
            ('Z', true, sel!(redo:)),
        ] {
            assert_eq!(route(key, shift, false), Some(Route::Edit(action)));
        }
        // An arrow key is not a browser shortcut; AppKit delivers it unchanged.
        assert_eq!(route('\u{f700}', true, false), None);
    }

    #[test]
    fn browser_chrome_shortcuts_are_not_sent_as_web_edits() {
        for (key, expected) in [
            ('l', Shortcut::FocusOmnibox),
            ('t', Shortcut::NewTab),
            ('w', Shortcut::Close),
        ] {
            assert_eq!(route(key, false, false), Some(Route::Browser(expected)));
        }
        assert_eq!(route('r', false, false), Some(Route::Browser(Shortcut::Reload)));
        assert_eq!(route('f', false, false), None);
    }
}
