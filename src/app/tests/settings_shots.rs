// SPDX-License-Identifier: GPL-3.0-only

//! Draws every Settings category to PNG for visual review.
//!
//! Ignored by default, since it needs a GPU and writes files:
//!
//! ```sh
//! ELARIS_SETTINGS_SHOTS=/some/dir cargo test --locked settings_screenshots -- --ignored
//! ```

use super::*;
use elaris_ui::render::{Gpu, Offscreen, Renderer, write_png};

const SCALE: f32 = 2.0;
const SIZES: [(&str, (f32, f32)); 2] = [("wide", (1280.0, 860.0)), ("narrow", (640.0, 860.0))];
#[test]
#[ignore = "writes screenshots to $ELARIS_SETTINGS_SHOTS"]
fn settings_screenshots() {
    let dir = std::path::PathBuf::from(
        std::env::var_os("ELARIS_SETTINGS_SHOTS").expect("set ELARIS_SETTINGS_SHOTS to a folder"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let only = std::env::var("ELARIS_SETTINGS_ONLY").ok();
    let gpu = Gpu::headless();
    for dark in [false, true] {
        for (size_name, size) in SIZES {
            for key in crate::ui::internal::settings_categories()
                .chain(["search-results", "empty-results"])
            {
                if only.as_deref().is_some_and(|only| !key.contains(only)) {
                    continue;
                }
                let mut state = AppState::new(Some("elaris://settings"));
                // Glass over an empty offscreen target only greys the window.
                state.settings.glass_enabled = false;
                match key {
                    "search-results" => state.settings_search.text = "tab".into(),
                    "empty-results" => state.settings_search.text = "zzzz".into(),
                    _ => state.page_category = Some(key),
                }
                let mut runtime = elaris_ui::Runtime::new(
                    state,
                    crate::ui::view,
                    size,
                    elaris_ui::Env::new(dark, SCALE),
                );
                // Long enough for the layout to settle after the first measurement.
                for _ in 0..90 {
                    runtime.frame(0.016);
                }
                let (width, height) = ((size.0 * SCALE) as u32, (size.1 * SCALE) as u32);
                let mut renderer = Renderer::new(&gpu.device, elaris_ui::render::OFFSCREEN_FORMAT);
                let target = Offscreen::new(&gpu.device, width, height);
                renderer.render_runtime_to_offscreen(
                    &gpu.device,
                    &gpu.queue,
                    &target,
                    &mut runtime,
                );
                let theme = if dark { "dark" } else { "light" };
                let name = format!(
                    "{}-{size_name}-{theme}.png",
                    key.trim_start_matches("settings-")
                );
                write_png(&dir.join(name), width, height, &target.read(&gpu.device)).unwrap();
            }
        }
    }
}
