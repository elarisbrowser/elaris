// SPDX-License-Identifier: GPL-3.0-only

//! Place a live AppKit view behind Rune's frame without taking snapshots.

use std::ptr::NonNull;

use elaris_ui::NativeSurface;
use objc2_05::rc::Retained;
use objc2_05::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2_05::{ClassType, msg_send, msg_send_id, sel};
use objc2_app_kit_02::NSView;
use objc2_foundation_02::NSPoint;

use super::EXPERIMENT;

pub(super) fn make_surface() -> Option<NativeSurface> {
    // Register an empty layer with Rune's existing native-surface compositor.
    // It provides the alpha cutout and puts Metal above the live AppKit view.
    let class = AnyClass::get("CALayer")?;
    // SAFETY: QuartzCore is loaded and this is a retained CALayer on the main thread.
    let layer: Retained<AnyObject> = unsafe { msg_send_id![class, new] };
    let surface = NativeSurface::new();
    surface.enable_native_input_gate();
    unsafe { surface.set_layer(NonNull::new(Retained::as_ptr(&layer).cast_mut().cast())) };
    Some(surface)
}

pub(super) fn container_class() -> Option<&'static AnyClass> {
    const NAME: &str = "ElarisWebKitPreviewUnderlay";
    if let Some(class) = AnyClass::get(NAME) {
        return Some(class);
    }
    let mut builder = ClassBuilder::new(NAME, NSView::class())?;
    // SAFETY: hitTest: takes a point in the superview's coordinates and returns an NSView.
    unsafe {
        builder.add_method(
            sel!(hitTest:),
            hit_test as unsafe extern "C" fn(*mut NSView, Sel, NSPoint) -> *mut NSView,
        );
    }
    Some(builder.register())
}

unsafe extern "C" fn hit_test(view: *mut NSView, _: Sel, point: NSPoint) -> *mut NSView {
    // SAFETY: AppKit owns the live receiver of this method.
    let Some(container) = (unsafe { view.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let Some(parent) = superview(container) else {
        return std::ptr::null_mut();
    };
    // Convert from superview coordinates (hitTest: contract) to window coordinates.
    let window_point: NSPoint = unsafe {
        msg_send![&*parent, convertPoint: point, toView: std::ptr::null::<NSView>()]
    };
    if !allows_window_point(container, window_point) {
        return std::ptr::null_mut();
    }
    // SAFETY: Dispatch to NSView so it finds the WKWebView's real native responder.
    unsafe { msg_send![super(container, NSView::class()), hitTest: point] }
}

fn superview(container: &NSView) -> Option<Retained<NSView>> {
    // SAFETY: Access takes place only on AppKit's main thread.
    unsafe { msg_send_id![container, superview] }
}

pub(super) fn window_ui_point(container: &NSView, point: NSPoint) -> Option<[f32; 2]> {
    let parent = superview(container)?;
    let local: NSPoint = unsafe {
        msg_send![&*parent, convertPoint: point, fromView: std::ptr::null::<NSView>()]
    };
    let bounds = parent.bounds();
    let x = local.x - bounds.origin.x;
    let y = local.y - bounds.origin.y;
    let y = if parent.isFlipped() { y } else { bounds.size.height - y };
    Some([x as f32, y as f32])
}

pub(super) fn allows_window_point(container: &NSView, point: NSPoint) -> bool {
    let Some(point) = window_ui_point(container, point) else { return false };
    EXPERIMENT.with(|slot| {
        let Ok(slot) = slot.try_borrow() else { return false };
        slot.as_ref()
            .and_then(|experiment| experiment.host.as_ref())
            .filter(|host| host.frame.is_some() && std::ptr::eq(&*host.container, container))
            .is_some_and(|host| host.surface.native_input_allows(point))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_preview_routes_only_uncovered_points() {
        let surface = NativeSurface::new();
        surface.enable_native_input_gate();
        surface.update_native_input(Some([10.0, 10.0, 100.0, 100.0]), vec![[30.0, 20.0, 80.0, 60.0]]);
        assert!(surface.native_input_allows([25.0, 25.0]));
        assert!(!surface.native_input_allows([40.0, 25.0]));
        assert!(!surface.native_input_allows([5.0, 25.0]));
    }
}
