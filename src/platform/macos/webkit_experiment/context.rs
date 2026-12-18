// SPDX-License-Identifier: GPL-3.0-only

//! Read the clicked WebKit element in an isolated script world, then build an Elaris menu.

use block2::RcBlock;
use objc2_05::rc::Retained;
use objc2_05::runtime::{AnyClass, AnyObject};
use objc2_05::{msg_send, msg_send_id, sel};
use objc2_app_kit_02::{NSApplication, NSEvent, NSView, NSWindow};
use objc2_foundation_02::{MainThreadMarker, NSPoint, NSString};
use serde::Deserialize;

use crate::app::AppState;
use crate::ui::viewport::PageEdit;

use super::{EXPERIMENT, keyboard, navigation, owns_tab, underlay};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Context {
    pub(crate) link: Option<String>,
    pub(crate) image: Option<String>,
    pub(crate) selection: String,
    pub(crate) editable: bool,
}

impl Context {
    fn from_script(json: &str) -> Self {
        let mut context: Self = serde_json::from_str(json).unwrap_or_default();
        context.link = context.link.filter(|url| navigation::is_web_url(url));
        context.image = context.image.filter(|url| navigation::is_web_url(url));
        context
    }
}

pub(super) fn open_from_event(owner: u64, event: &NSEvent) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(window) = (unsafe { event.window(mtm) }) else { return false };
    let point = unsafe { event.locationInWindow() };
    // Clone the required views before querying the hit gate; it also reads EXPERIMENT.
    let target = EXPERIMENT.with_borrow(|slot| {
        let experiment = slot.as_ref().filter(|experiment| experiment.owner == owner)?;
        let host = experiment.host.as_ref().filter(|host| host.frame.is_some())?;
        Some((experiment.tab, host.container.clone(), host.view.clone()))
    });
    let Some((id, container, view)) = target else { return false };
    let view_window: Option<Retained<NSWindow>> = unsafe { msg_send_id![&*container, window] };
    if !view_window.is_some_and(|owner_window| std::ptr::eq(&*window, &*owner_window))
        || !underlay::allows_window_point(&container, point)
    {
        return false;
    }
    let Some([x, y]) = underlay::window_ui_point(&container, point) else { return false };
    let anchor = elaris_ui::PointerPress { x, y };
    let local: NSPoint = unsafe {
        msg_send![&*view, convertPoint: point, fromView: std::ptr::null::<NSView>()]
    };
    let css_y = if view.isFlipped() { local.y } else { view.bounds().size.height - local.y };
    let generation = EXPERIMENT.with_borrow_mut(|slot| {
        let experiment = slot.as_mut().expect("live native preview");
        experiment.context_generation = experiment.context_generation.wrapping_add(1);
        experiment.context_generation
    });
    let Some(world_class) = AnyClass::get("WKContentWorld") else {
        super::super::menu::open_webkit_menu(owner, id, anchor, Context::default());
        return true;
    };
    let script = include_str!("context.js").replace(
        "__POINT__",
        &format!("{:.4},{css_y:.4}", local.x),
    );
    let script = NSString::from_str(&script);
    let callback = RcBlock::new(move |result: *mut AnyObject, _: *mut AnyObject| {
        let still_current = EXPERIMENT.with_borrow(|slot| {
            slot.as_ref().is_some_and(|experiment| {
                experiment.owner == owner
                    && experiment.tab == id
                    && experiment.context_generation == generation
                    && experiment.host.as_ref().is_some_and(|host| host.frame.is_some())
            })
        });
        if !still_current {
            return;
        }
        // SAFETY: WebKit keeps the JSON string returned by our script alive for this callback.
        let json = unsafe { result.as_ref() }.and_then(|object| {
            let is_string: bool = unsafe { msg_send![object, isKindOfClass: objc2_05::class!(NSString)] };
            // SAFETY: The Objective-C runtime just checked the object's class.
            is_string.then(|| unsafe { &*result.cast::<NSString>() })
        });
        let info = json.map(|json| Context::from_script(&json.to_string())).unwrap_or_default();
        super::super::menu::open_webkit_menu(owner, id, anchor, info);
    });
    // SAFETY: WKContentWorld and WKWebView are live on the main thread. Passing nil
    // for the frame confines the query to the main frame; cross-origin frame contents
    // aren't inspected. No script is installed in the page's own JavaScript world.
    unsafe {
        let world: Retained<AnyObject> = msg_send_id![world_class, defaultClientWorld];
        let _: () = msg_send![
            &*view,
            evaluateJavaScript: &*script,
            inFrame: std::ptr::null::<AnyObject>(),
            inContentWorld: &*world,
            completionHandler: &*callback
        ];
    }
    true
}

pub(crate) fn edit_from_menu(state: &AppState, edit: PageEdit) {
    if !state.browser.active_tab().is_some_and(|tab| owns_tab(state, tab)) {
        return;
    }
    let focused_view = EXPERIMENT.with_borrow(|slot| {
        let host = slot.as_ref()?.host.as_ref()?;
        let window: Option<Retained<NSWindow>> = unsafe { msg_send_id![&*host.view, window] };
        let window = window?;
        if host.frame.is_some() && keyboard::owns_focus(&window, &host.container) {
            Some(host.view.clone())
        } else {
            None
        }
    });
    if focused_view.is_none() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let selector = match edit {
        PageEdit::Cut => sel!(cut:),
        PageEdit::Copy => sel!(copy:),
        PageEdit::Paste => sel!(paste:),
        PageEdit::SelectAll => sel!(selectAll:),
    };
    // SAFETY: The active native responder was just verified inside this preview.
    unsafe { NSApplication::sharedApplication(mtm).sendAction_to_from(selector, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_rejects_non_web_destinations_without_losing_selection() {
        let menu = Context::from_script(
            r#"{"link":"javascript:alert(1)","image":"https://example.org/photo.png","selection":"sample","editable":true}"#,
        );
        assert!(menu.link.is_none());
        assert_eq!(menu.image.as_deref(), Some("https://example.org/photo.png"));
        assert_eq!(menu.selection, "sample");
        assert!(menu.editable);
    }
}
