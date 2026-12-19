// SPDX-License-Identifier: GPL-3.0-only

//! Draws the save and update popovers to PNG, light and dark, in each address field, and the
//! key button alone once the popover is closed. Draws the fill menu under a login field and from
//! the key button.
//!
//! Ignored by default, since it needs a GPU and writes files:
//!
//! ```sh
//! ELARIS_PASSWORD_SHOTS=/some/dir cargo test --locked password_screenshots -- --ignored
//! ELARIS_PASSWORD_SHOTS=/some/dir cargo test --locked fill_menu_screenshots -- --ignored
//! ```

use super::passwords::{commit, focus_field, seed, settle, submit, window_at};
use elaris::engine_api::LoginFieldKind;
use elaris_core::settings::AddressBarPosition;
use elaris_ui::render::{Gpu, Offscreen, Renderer, write_png};

const SIZE: (f32, f32) = (1000.0, 640.0);
const SCALE: f32 = 2.0;

/// Draws one runtime's frames. The renderer lives as long as the runtime: the runtime uploads
/// each glyph once, so a fresh renderer would draw its later frames without text.
struct Camera<'a> {
    gpu: &'a Gpu,
    renderer: Renderer,
    target: Offscreen,
}

impl<'a> Camera<'a> {
    fn new(gpu: &'a Gpu) -> Self {
        let (width, height) = pixels();
        Self {
            gpu,
            renderer: Renderer::new(&gpu.device, elaris_ui::render::OFFSCREEN_FORMAT),
            target: Offscreen::new(&gpu.device, width, height),
        }
    }

    fn capture(
        &mut self,
        runtime: &mut elaris_ui::Runtime<super::AppState>,
        path: &std::path::Path,
    ) {
        let (width, height) = pixels();
        self.renderer.render_runtime_to_offscreen(
            &self.gpu.device,
            &self.gpu.queue,
            &self.target,
            runtime,
        );
        write_png(path, width, height, &self.target.read(&self.gpu.device)).unwrap();
    }
}

fn pixels() -> (u32, u32) {
    ((SIZE.0 * SCALE) as u32, (SIZE.1 * SCALE) as u32)
}

fn shots_dir() -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(
        std::env::var_os("ELARIS_PASSWORD_SHOTS").expect("set ELARIS_PASSWORD_SHOTS to a folder"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "writes screenshots to $ELARIS_PASSWORD_SHOTS"]
fn password_screenshots() {
    let dir = shots_dir();
    let gpu = Gpu::headless();
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        for position in AddressBarPosition::ALL {
            let layout = format!("{position:?}").to_lowercase();
            for (name, update) in [("save", false), ("update", true)] {
                let mut window = window_at(false, position, SIZE, elaris_ui::Env::new(dark, SCALE));
                let mut camera = Camera::new(&gpu);
                if update {
                    seed(&window.service, "ada@example.com", "old-password");
                }
                submit(&mut window, "ada@example.com", "correct-horse-battery");
                for _ in 0..60 {
                    window.runtime.frame(0.016);
                }
                camera.capture(
                    &mut window.runtime,
                    &dir.join(format!("{name}-{layout}-{theme}.png")),
                );
                if !update {
                    window.runtime.update(|state, _| {
                        let tab = state.browser.active_tab().unwrap().id();
                        state.toggle_password_popover(tab);
                    });
                    settle(&mut window);
                    camera.capture(
                        &mut window.runtime,
                        &dir.join(format!("closed-{layout}-{theme}.png")),
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "writes screenshots to $ELARIS_PASSWORD_SHOTS"]
fn fill_menu_screenshots() {
    let dir = shots_dir();
    let gpu = Gpu::headless();
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        for position in AddressBarPosition::ALL {
            let layout = format!("{position:?}").to_lowercase();
            let mut window = window_at(false, position, SIZE, elaris_ui::Env::new(dark, SCALE));
            let mut camera = Camera::new(&gpu);
            seed(&window.service, "ada@example.com", "correct-horse-battery");
            seed(&window.service, "grace@example.com", "another-password");
            commit(&mut window, "https://a.example/login");
            // A 240 by 32 point password field, in device pixels.
            let field = [80, 120, 240, 32].map(|points| points * SCALE as i32);
            focus_field(
                &mut window,
                Some(("https://a.example", LoginFieldKind::Password, field)),
            );
            for _ in 0..60 {
                window.runtime.frame(0.016);
            }
            camera.capture(
                &mut window.runtime,
                &dir.join(format!("fill-field-{layout}-{theme}.png")),
            );
            // A field near the bottom: the menu opens above it.
            let low = [80, 540, 240, 32].map(|points| points * SCALE as i32);
            focus_field(
                &mut window,
                Some(("https://a.example", LoginFieldKind::Password, low)),
            );
            for _ in 0..60 {
                window.runtime.frame(0.016);
            }
            camera.capture(
                &mut window.runtime,
                &dir.join(format!("fill-low-field-{layout}-{theme}.png")),
            );
            focus_field(&mut window, None);
            window.runtime.update(|state, _| state.press_password_key());
            settle(&mut window);
            camera.capture(
                &mut window.runtime,
                &dir.join(format!("fill-key-{layout}-{theme}.png")),
            );
        }
    }
}
