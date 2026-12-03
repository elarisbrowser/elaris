// SPDX-License-Identifier: GPL-3.0-only

//! Frosted panels that float over the page and blur it.

use elaris_ui::{Color, El, SystemMaterial};

pub(crate) trait Frosted {
    /// With `on`, blurs what Rune draws behind the element by `sigma` and tints it with `tint`;
    /// otherwise the element keeps its own fill.
    fn frosted(self, on: bool, tint: Color, sigma: f32) -> Self;

    /// With `on`, backs the element with Liquid Glass on macOS, drawn in the glass overlay over
    /// the window itself, so it blurs everything beneath. Elsewhere it frosts: blurs
    /// what Rune draws behind it by `sigma` under `tint`. Otherwise the element keeps its own
    /// fill, which also shows wherever the glass can't be drawn.
    fn liquid_glass(self, on: bool, tint: Color, sigma: f32) -> Self;
}

impl Frosted for El {
    fn frosted(self, on: bool, tint: Color, sigma: f32) -> Self {
        if on {
            self.backdrop_blur(sigma).fill(tint)
        } else {
            self
        }
    }

    fn liquid_glass(self, on: bool, tint: Color, sigma: f32) -> Self {
        if !on {
            self
        } else if cfg!(elaris_ui = "macos") {
            self.system_material(SystemMaterial::Glass)
        } else {
            self.frosted(true, tint, sigma)
        }
    }
}
