//! A transparent drawable for a subtree of the owning AppKit window.

#![allow(unsafe_code)]

use std::collections::{HashMap, HashSet};

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::render::{Gpu, Renderer};
use crate::runtime::RuntimeCore;

#[derive(Default)]
pub(crate) struct Hosts {
    by_key: HashMap<&'static str, Embedded>,
}

struct Embedded {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    container: Retained<AnyObject>,
    layer: Retained<AnyObject>,
    device: crate::compose::DeviceKey,
    srgb: bool,
    geometry: Option<(NSRect, f64, u32, usize)>,
    pending: Option<(wgpu::SurfaceTexture, crate::runtime::SubtreeCapture)>,
}

impl Drop for Embedded {
    fn drop(&mut self) {
        // SAFETY: the window host owns this view on the AppKit main thread.
        unsafe { let _: () = msg_send![&*self.container, removeFromSuperview]; }
    }
}

impl Embedded {
    fn new(window: &winit::window::Window, gpu: &Gpu, device: crate::compose::DeviceKey, size: (u32, u32), srgb: bool) -> Option<Self> {
        let parent = super::content_view(window)?;
        let host_class = crate::system_material::macos::host_class()?;
        let glass = AnyClass::get(c"NSGlassEffectView");
        // SAFETY: all AppKit objects are created and used on the window event thread. The
        // wrapper opts out of hit testing so the existing winit view handles input and IME.
        let (container, layer): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
            let container: Retained<AnyObject> = msg_send![host_class, new];
            let effect: Retained<AnyObject> = msg_send![glass.or_else(|| AnyClass::get(c"NSVisualEffectView"))?, new];
            let content: Retained<AnyObject> = msg_send![AnyClass::get(c"NSView")?, new];
            let layer: Retained<AnyObject> = msg_send![AnyClass::get(c"CAMetalLayer")?, new];
            let _: () = msg_send![&*layer, setOpaque: false];
            let _: () = msg_send![&*content, setLayer: &*layer];
            let _: () = msg_send![&*content, setWantsLayer: true];
            if glass.is_some() {
                let _: () = msg_send![&*effect, setContentView: &*content];
            } else {
                let _: () = msg_send![&*effect, setBlendingMode: 1isize]; // WithinWindow
                let _: () = msg_send![&*effect, setMaterial: 6isize]; // Popover
                let _: () = msg_send![&*effect, addSubview: &*content];
            }
            // Width and height sizable, relative to the enclosing view.
            let _: () = msg_send![&*content, setAutoresizingMask: 18usize];
            let _: () = msg_send![&*effect, setAutoresizingMask: 18usize];
            let _: () = msg_send![&*container, setWantsLayer: true];
            let backing: Retained<AnyObject> = msg_send![&*container, layer];
            // The window material host puts the main Metal layer at z = 1.
            let _: () = msg_send![&*backing, setZPosition: 2.0f64];
            let _: () = msg_send![&*container, addSubview: &*effect];
            (container, layer)
        };
        // SAFETY: the retained layer outlives the surface (field drop order) and is used on
        // the window thread.
        let surface = unsafe {
            gpu.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                Retained::as_ptr(&layer).cast_mut().cast(),
            )).ok()?
        };
        let (mut config, alpha) = crate::window::surface_config(&surface, &gpu.adapter, size, srgb, false)?;
        config.alpha_mode = alpha?;
        crate::window::configure(&surface, gpu, &config).ok()?;
        // SAFETY: addSubview:positioned:relativeTo: accepts NSWindowAbove and nil.
        unsafe {
            let _: () = msg_send![&*parent, addSubview: &*container, positioned: 1isize, relativeTo: std::ptr::null::<AnyObject>()];
        }
        Some(Self { surface, config, container, layer, device, srgb, geometry: None, pending: None })
    }
}

impl Hosts {
    pub(crate) fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.by_key.clear();
    }

    pub(crate) fn prepare(
        &mut self,
        window: &winit::window::Window,
        gpu: &Gpu,
        renderer: &mut Renderer,
        rt: &mut RuntimeCore,
    ) {
        if rt.native_glass().is_empty() || gpu.is_lost() {
            self.clear();
            rt.repaint_hosted_glass(Vec::new());
            return;
        }
        let declarations = rt.native_glass().to_vec();
        let mut ready = Vec::with_capacity(declarations.len());
        let mut seen = HashSet::with_capacity(declarations.len());
        for (order, (key, radius)) in declarations.into_iter().enumerate() {
            if !seen.insert(key) { continue; }
            let Some(node) = rt.native_glass_node(key) else { continue };
            if self.prepare_draw(key, radius, order, window, gpu, renderer, rt) {
                ready.push((key, node));
            }
        }

        // Failed and unmounted hosts release their swapchains and remove their views before
        // the parent drawable is encoded. Its normal paint pass covers all of those subtrees.
        self.by_key.retain(|key, _| ready.iter().any(|(active, _)| active == key));
        rt.repaint_hosted_glass(ready.into_iter().map(|(_, node)| node).collect());
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_draw(
        &mut self,
        key: &'static str,
        radius: u32,
        order: usize,
        window: &winit::window::Window,
        gpu: &Gpu,
        renderer: &mut Renderer,
        rt: &mut RuntimeCore,
    ) -> bool {
        if gpu.is_lost() { return false; }
        let Ok(capture) = rt.prepare_subtree_capture(key) else { return false };
        if capture.has_surfaces || capture.size.0.max(capture.size.1) > gpu.device.limits().max_texture_dimension_2d {
            return false;
        }
        let device = renderer.device_key();
        if self.by_key.get(key).is_some_and(|host| host.device != device || host.srgb != capture.srgb_blend) {
            self.by_key.remove(key);
        }
        let host = match self.by_key.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let Some(host) = Embedded::new(window, gpu, device, capture.size, capture.srgb_blend) else { return false };
                entry.insert(host)
            }
        };
        let scale = window.scale_factor();
        let Some(parent) = super::content_view(window) else { return false };
        let frame = frame_in_parent(parent.bounds(), parent.isFlipped(), capture.origin_px, capture.size, scale);
        let geometry = (frame, scale, radius, order);
        if host.geometry != Some(geometry) {
            // SAFETY: the host owns these live AppKit objects on the main thread.
            unsafe {
                let _: () = msg_send![&*host.container, setFrame: frame];
                let _: () = msg_send![&*host.layer, setContentsScale: scale];
                let backing: Retained<AnyObject> = msg_send![&*host.container, layer];
                let _: () = msg_send![&*backing, setZPosition: 2.0 + order as f64];
                let views: Retained<objc2_foundation::NSArray<AnyObject>> = msg_send![&*host.container, subviews];
                if let Some(effect) = views.firstObject()
                    && let Some(glass) = AnyClass::get(c"NSGlassEffectView")
                    && msg_send![&*effect, isKindOfClass: glass]
                {
                    let _: () = msg_send![&*effect, setCornerRadius: f64::from(radius)];
                }
            }
            host.geometry = Some(geometry);
        }
        if (host.config.width, host.config.height) != capture.size {
            let mut config = host.config.clone();
            (config.width, config.height) = capture.size;
            if crate::window::configure(&host.surface, gpu, &config).is_err() {
                return false;
            }
            host.config = config;
        }
        let drawable = match host.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => return false,
        };
        host.pending = Some((drawable, capture));
        true
    }

    /// Draws after the parent frame has been submitted. The shared renderer's instance buffer,
    /// glyph atlas and image textures can then be reused without racing the parent's queued work.
    pub(crate) fn draw_pending(&mut self, gpu: &Gpu, renderer: &mut Renderer, rt: &mut RuntimeCore) {
        if gpu.is_lost() { self.clear(); return; }
        for host in self.by_key.values_mut() {
            let Some((drawable, capture)) = host.pending.take() else { continue };
            let format = crate::window::blend_target(host.config.format, capture.srgb_blend);
            let target = drawable.texture.create_view(&wgpu::TextureViewDescriptor {
                format: (format != host.config.format).then_some(format),
                ..Default::default()
            });
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            renderer.draw_subtree(&gpu.device, &gpu.queue, &mut rt.images, &mut rt.text.atlas, &capture, format, &target, &mut encoder);
            renderer.submit(&gpu.queue, encoder);
            if gpu.is_lost() { return; }
            gpu.queue.present(drawable);
        }
    }
}

fn frame_in_parent(bounds: NSRect, flipped: bool, origin: [f32; 2], size: (u32, u32), scale: f64) -> NSRect {
    let width = f64::from(size.0) / scale;
    let height = f64::from(size.1) / scale;
    let x = f64::from(origin[0]) / scale;
    let y = f64::from(origin[1]) / scale;
    NSRect::new(
        NSPoint::new(bounds.origin.x + x, bounds.origin.y + if flipped { y } else { bounds.size.height - y - height }),
        NSSize::new(width, height),
    )
}

#[cfg(test)]
mod tests {
    use super::{NSPoint, NSRect, NSSize, frame_in_parent};

    #[test]
    fn frame_converts_pixels_to_parent_points() {
        let bounds = NSRect::new(NSPoint::new(5.0, 10.0), NSSize::new(400.0, 300.0));
        let flipped = frame_in_parent(bounds, true, [20.0, 60.0], (100, 40), 2.0);
        let standard = frame_in_parent(bounds, false, [20.0, 60.0], (100, 40), 2.0);
        assert_eq!(flipped, NSRect::new(NSPoint::new(15.0, 40.0), NSSize::new(50.0, 20.0)));
        assert_eq!(standard.origin, NSPoint::new(15.0, 260.0));
    }
}
