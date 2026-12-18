// SPDX-License-Identifier: GPL-3.0-only

//! Another browser's logo, for importing from it: the installed app's own icon, else a vendored
//! logo (see `assets/browser-logos/README.md`), else a badge with its initial.

use std::collections::HashMap;

use elaris_bookmark_import::Source;
use elaris_ui::{Color, El, Pixels, el, text};

/// Rasterised large enough for the transfer stage on a 2× display.
const RASTER_PX: u32 = 256;

fn svg(source: Source) -> Option<&'static [u8]> {
    macro_rules! logo {
        ($name:literal) => {
            Some(
                include_bytes!(concat!("../../../assets/browser-logos/", $name, ".svg")).as_slice(),
            )
        };
    }
    match source {
        Source::Brave => logo!("brave"),
        Source::Chrome => logo!("chrome"),
        Source::Chromium => logo!("chromium"),
        Source::Edge => logo!("edge"),
        Source::Firefox => logo!("firefox"),
        Source::Opera => logo!("opera"),
        Source::Safari => logo!("safari"),
        Source::Vivaldi => logo!("vivaldi"),
        _ => None,
    }
}

/// The badge colour for a browser without a logo, close to its own brand colour.
fn badge(source: Source) -> Color {
    let hex = match source {
        Source::Arc => "#3139fb",
        Source::Dia => "#1f1f24",
        Source::Ardia => "#7a5cff",
        Source::Helium => "#2f6df6",
        Source::Zen => "#f76f53",
        Source::LibreWolf => "#00acff",
        Source::Waterfox => "#1b6fd1",
        Source::Floorp => "#4b6bfb",
        _ => "#6b7280",
    };
    elaris_ui::color::hex(hex).unwrap_or(Color::BLACK)
}

thread_local! {
    static CACHE: std::cell::RefCell<HashMap<Source, Option<Pixels>>> = Default::default();
}

/// `source`'s logo, `size` points square.
fn raster(source: Source) -> Option<Pixels> {
    let app = source
        .app()
        .and_then(|path| elaris_ui::image::app_icon_rgba(&path, RASTER_PX).ok());
    let vendored =
        || svg(source).and_then(|bytes| elaris_ui::image::svg_rgba(bytes, RASTER_PX).ok());
    app.or_else(vendored)
        .map(|(w, h, rgba)| Pixels::from_rgba(w, h, rgba))
}

pub(crate) fn view(source: Source, size: f32) -> El {
    let pixels = CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(source)
            .or_insert_with(|| raster(source))
            .clone()
    });
    if let Some(pixels) = pixels {
        return el().size(size, size).pixels(&pixels).a11y_hidden();
    }
    let initial = source.label().chars().next().unwrap_or('?').to_string();
    el().size(size, size)
        .radius(size * 0.28)
        .fill(badge(source))
        .center()
        .a11y_hidden()
        .child(
            text(initial)
                .font(elaris_ui::TextStyle::new(size * 0.5, 700.))
                .color(Color::WHITE),
        )
}
