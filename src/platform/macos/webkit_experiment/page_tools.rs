// SPDX-License-Identifier: GPL-3.0-only

//! Native source inspection and screenshots for the opted-in WebKit pane.

use std::path::Path;

use block2::RcBlock;
use elaris_ui::{FileDialogOptions, Tx};
use objc2_05::rc::Retained;
use objc2_05::runtime::{AnyClass, AnyObject};
use objc2_05::{class, msg_send, msg_send_id};
use objc2_app_kit_02::{NSView, NSWindow};
use objc2_foundation_02::{NSPoint, NSRect, NSSize, NSString};

use crate::app::AppState;

use super::{EXPERIMENT, owns_tab};

fn active_view(state: &AppState) -> Option<Retained<NSView>> {
    if !state.browser.active_tab().is_some_and(|tab| owns_tab(state, tab)) {
        return None;
    }
    EXPERIMENT.with_borrow(|slot| Some(slot.as_ref()?.host.as_ref()?.view.clone()))
}

pub(crate) fn show_source(state: &AppState) {
    let Some(view) = active_view(state) else { return };
    let owner = state.window_id;
    let window: Option<Retained<NSWindow>> = unsafe { msg_send_id![&*view, window] };
    let Some(window) = window else { return };
    let Some(world_class) = AnyClass::get("WKContentWorld") else { return };
    let script = NSString::from_str("document.documentElement?.outerHTML.slice(0, 1000000) ?? ''");
    let callback = RcBlock::new(move |result: *mut NSString, _: *mut AnyObject| {
        // SAFETY: The script returns a string or reports a nil result on failure.
        let Some(source) = (unsafe { result.as_ref() }) else {
            super::super::menu::report_webkit_error(owner, "Could not read the WebKit page source".into());
            return;
        };
        show_source_sheet(&window, source);
    });
    // SAFETY: Execute the fixed script in WebKit's isolated client world on the main thread.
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
}

fn show_source_sheet(window: &NSWindow, source: &NSString) {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(650.0, 420.0));
    // SAFETY: A non-editable AppKit text view displays the source as literal text, never HTML.
    unsafe {
        let alert: Retained<AnyObject> = msg_send_id![class!(NSAlert), new];
        let alloc = msg_send_id![class!(NSScrollView), alloc];
        let scroll: Retained<NSView> = msg_send_id![alloc, initWithFrame: frame];
        let alloc = msg_send_id![class!(NSTextView), alloc];
        let text: Retained<NSView> = msg_send_id![alloc, initWithFrame: frame];
        let font: Retained<AnyObject> =
            msg_send_id![class!(NSFont), monospacedSystemFontOfSize: 12.0f64, weight: 0.0f64];
        let _: () = msg_send![&*text, setFont: &*font];
        let _: () = msg_send![&*text, setEditable: false];
        let _: () = msg_send![&*text, setString: source];
        let _: () = msg_send![&*scroll, setHasVerticalScroller: true];
        let _: () = msg_send![&*scroll, setDocumentView: &*text];
        let title = NSString::from_str("Page Source (DOM)");
        let detail = NSString::from_str("Current markup, up to one million characters.");
        let done = NSString::from_str("Done");
        let _: () = msg_send![&*alert, setMessageText: &*title];
        let _: () = msg_send![&*alert, setInformativeText: &*detail];
        let _: () = msg_send![&*alert, setAccessoryView: &*scroll];
        let _: *mut AnyObject = msg_send![&*alert, addButtonWithTitle: &*done];
        let retained = alert.clone();
        let finish = RcBlock::new(move |_: isize| { let _ = &retained; });
        let _: () = msg_send![&*alert, beginSheetModalForWindow: window, completionHandler: &*finish];
    }
}

pub(crate) fn capture_page(state: &AppState, tx: &mut Tx, full: bool) {
    let Some(tab) = state.browser.active_tab().filter(|tab| owns_tab(state, tab)) else { return };
    let id = tab.id();
    let address = tab.webkit_address.clone();
    let options = FileDialogOptions {
        title: (if full { "Screenshot Full Page" } else { "Take Screenshot" }).into(),
        file_name: Some("Elaris Page.png".into()),
        ..Default::default()
    }
    .filter("PNG image", &["png"]);
    tx.save_file(options, move |state: &mut AppState, result, _| {
        let path = match result {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                state.address_error = Some(error.to_string());
                return;
            }
        };
        if !state.browser.active_tab().is_some_and(|tab| {
            tab.id() == id && tab.webkit_address == address
        }) {
            state.address_error = Some("The WebKit page changed before capture".into());
            return;
        }
        let Some(view) = active_view(state) else { return };
        let owner = state.window_id;
        save_view_png(&view, full, path, move |saved| {
            if let Err(error) = saved {
                super::super::menu::report_webkit_error(owner, error.into());
            }
        });
    });
}

fn save_view_png(
    view: &NSView,
    full: bool,
    path: std::path::PathBuf,
    finished: impl Fn(Result<(), &'static str>) + 'static,
) {
    let callback = RcBlock::new(move |result: *mut AnyObject, _: *mut AnyObject| {
        let saved = if result.is_null() {
            Err("WebKit could not capture this page")
        } else {
            // SAFETY: WebKit supplies an NSImage for a visible capture or NSData for PDF.
            unsafe { save_capture(result, full, &path) }
        };
        finished(saved);
    });
    // SAFETY: This WKWebView is retained by the caller on AppKit's main thread.
    unsafe {
        if full {
            let _: () = msg_send![
                view, createPDFWithConfiguration: std::ptr::null::<AnyObject>(),
                completionHandler: &*callback
            ];
        } else {
            let _: () = msg_send![
                view, takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(),
                completionHandler: &*callback
            ];
        }
    }
}

pub(super) fn smoke_capture(state: &AppState) {
    let Some(directory) = std::env::var_os("ELARIS_WEBKIT_SMOKE_CAPTURE_DIR").map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
    else {
        return;
    };
    let Some(view) = active_view(state) else { return };
    let snapshot = directory.join("viewport.png");
    let full_page = directory.join("full-page.png");
    let view_for_full = view.clone();
    eprintln!("ELARIS_WEBKIT_EXPERIMENT: starting viewport PNG capture");
    save_view_png(&view, false, snapshot, move |result| match result {
        Ok(()) => {
            eprintln!("ELARIS_WEBKIT_EXPERIMENT: viewport PNG saved; starting full-page capture");
            save_view_png(&view_for_full, true, full_page.clone(), |result| match result {
                Ok(()) => eprintln!("ELARIS_WEBKIT_EXPERIMENT: full-page PNG saved"),
                Err(error) => eprintln!("ELARIS_WEBKIT_EXPERIMENT: full-page capture failed: {error}"),
            });
        }
        Err(error) => eprintln!("ELARIS_WEBKIT_EXPERIMENT: viewport capture failed: {error}"),
    });
}

fn bounded_image_size(size: NSSize) -> bool {
    size.width.is_finite() && size.height.is_finite()
        && size.width > 0.0 && size.height > 0.0
        && size.width <= 16_384.0 && size.height <= 16_384.0
        && size.width * size.height <= 8_000_000.0
}

unsafe fn save_capture(
    result: *mut AnyObject,
    full: bool,
    path: &Path,
) -> Result<(), &'static str> {
    let output = path.to_str().ok_or("The screenshot path isn't valid UTF-8")?;
    let output = NSString::from_str(output);
    // SAFETY: Every returned object is retained until encoding and writing complete.
    unsafe {
        let image: Option<Retained<AnyObject>> = if full {
            let allocated = msg_send_id![class!(NSImage), alloc];
            msg_send_id![allocated, initWithData: result]
        } else {
            Retained::retain(result)
        };
        let image = image.ok_or("WebKit did not return a usable image")?;
        let size: NSSize = msg_send![&*image, size];
        if !bounded_image_size(size) {
            return Err("This WebKit page is too large to save as a PNG");
        }
        let tiff: Option<Retained<AnyObject>> = msg_send_id![&*image, TIFFRepresentation];
        let tiff = tiff.ok_or("Could not rasterize the WebKit screenshot")?;
        let bitmap: Option<Retained<AnyObject>> =
            msg_send_id![class!(NSBitmapImageRep), imageRepWithData: &*tiff];
        let bitmap = bitmap.ok_or("Could not decode the WebKit screenshot")?;
        let properties: Retained<AnyObject> = msg_send_id![class!(NSDictionary), dictionary];
        let png_type = objc2_app_kit_06::NSBitmapImageFileType::PNG.0;
        let png: Option<Retained<AnyObject>> =
            msg_send_id![&*bitmap, representationUsingType: png_type, properties: &*properties];
        let png = png.ok_or("Could not encode the WebKit screenshot as PNG")?;
        let saved: bool = msg_send![&*png, writeToFile: &*output, atomically: true];
        saved.then_some(()).ok_or("Could not write the WebKit screenshot file")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_page_capture_has_a_bounded_raster_size() {
        assert!(bounded_image_size(NSSize::new(1_200.0, 5_000.0)));
        assert!(!bounded_image_size(NSSize::new(5_000.0, 5_000.0)));
        assert!(!bounded_image_size(NSSize::new(f64::NAN, 1.0)));
        assert!(!bounded_image_size(NSSize::new(0.0, 1.0)));
    }
}
