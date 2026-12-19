// SPDX-License-Identifier: GPL-3.0-only

//! Captures the visible display composite for a browser window. This includes native glass
//! mirror windows that macOS treats as separate windows from the Rune window.

use std::path::Path;

use objc2_06::AnyThread;
use objc2_06::runtime::AnyObject;
use objc2_app_kit_06::{NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey};
use objc2_core_foundation_06::{CGPoint, CGRect, CGSize};
#[allow(deprecated)]
use objc2_core_graphics_06::{
    CGWindowImageOption, CGWindowListCreateImage, CGWindowListOption, kCGNullWindowID,
};
use objc2_foundation_02::{MainThreadMarker, NSRect};
use objc2_foundation_06::{NSDictionary, NSURL};

/// Capture the on-screen browser window and save it as a PNG at `path`.
pub(crate) fn capture(window_id: u64, path: &Path) -> Result<(), String> {
    let window = crate::app::native_window(window_id)
        .ok_or_else(|| "the browser window is no longer available".to_owned())?;
    let frame = crate::platform::macos::window::with_window(&window, |native| {
        let frame = native.frame();
        let main = MainThreadMarker::new().expect("window capture runs on the main thread");
        // Quartz window-list coordinates start at the primary display's top-left, whatever
        // display the window is on, so flip against the primary screen, not the focused one.
        let primary = objc2_app_kit_02::NSScreen::screens(main)
            .iter()
            .next()
            .expect("AppKit has a primary screen while a window is open")
            .frame();
        quartz_frame(frame, primary)
    })
    .ok_or_else(|| "could not read the browser window frame".to_owned())?;

    // This deprecated Quartz API remains available on macOS 14, which Elaris supports. It
    // captures the visible desktop composite within the frame, including the separate glass panel.
    #[allow(deprecated)]
    let image = CGWindowListCreateImage(
        frame,
        CGWindowListOption::OptionOnScreenOnly,
        kCGNullWindowID,
        CGWindowImageOption::Default,
    )
    .ok_or_else(|| "macOS did not return an image for the browser window".to_owned())?;

    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    let properties = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
    // SAFETY: `properties` is an empty dictionary, so it contains no values with an invalid type.
    let data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
    }
    .ok_or_else(|| "macOS could not encode the screenshot as PNG".to_owned())?;

    let path = path.to_string_lossy();
    let path = objc2_foundation_06::NSString::from_str(&path);
    let file_url = NSURL::fileURLWithPath(&path);
    if !data.writeToURL_atomically(&file_url, true) {
        return Err("macOS could not write the screenshot file".to_owned());
    }
    Ok(())
}

/// The window frame in Quartz display coordinates, which start at the primary display's top-left.
fn quartz_frame(frame: NSRect, primary: NSRect) -> CGRect {
    CGRect::new(
        CGPoint::new(
            frame.origin.x,
            primary.origin.y + primary.size.height - frame.origin.y - frame.size.height,
        ),
        CGSize::new(frame.size.width, frame.size.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation_02::{NSPoint, NSSize};

    #[test]
    fn quartz_frame_flips_against_the_primary_screen() {
        let primary = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1512.0, 982.0));
        let window = NSRect::new(NSPoint::new(120.0, 200.0), NSSize::new(800.0, 600.0));
        let captured = quartz_frame(window, primary);
        assert_eq!(captured.origin.x, 120.0);
        assert_eq!(captured.origin.y, 982.0 - 200.0 - 600.0);
        assert_eq!(captured.size.width, 800.0);
        assert_eq!(captured.size.height, 600.0);
    }
}
