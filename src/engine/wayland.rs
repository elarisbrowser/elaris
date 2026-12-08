// SPDX-License-Identifier: GPL-3.0-only

//! Page frames shown in a Wayland subsurface, as Ladybird's own Linux UI shows them
//! (`UI/Qt/WaylandPageSurface.cpp`): each frame's dmabuf, the backing store Ladybird's Compositor
//! painted it into, is attached to a `wl_surface` of the tab's, which Rune puts under its window
//! (`NativeSurface::set_wayland_surface`). Each frame shows at its own size from the top-left
//! corner, as Ladybird's own UI shows it: a frame drawn for an older size loses its edge where it
//! is too big, and leaves the chrome's backdrop showing where it is too small, until the next one
//! comes. A stretched frame would make the page jump in scale when that one comes. The desktop's
//! compositor shows each frame as it is committed, or scans it out, with no copy and no frame of
//! the window's.
//!
//! The surfaces live on the windows' own display connection, in a queue of their own that a
//! thread dispatches. A backing store's buffer is made once, asynchronously, so that a dmabuf the
//! compositor can't import fails that buffer alone instead of the connection the windows use. The
//! compositor may read a buffer until it releases it; until then the store stays out of Ladybird's
//! hands.

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::fd::{AsFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use elaris_ui::native_surface::linux::WaylandSurface;
use wayland_backend::client::Backend;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::{
    self, ZwpLinuxBufferParamsV1,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

// Only the engine thread, which a build without the bridge lacks, asks for the device.
#[cfg(any(test, feature = "ladybird-bridge"))]
mod device;
#[cfg(feature = "ladybird-bridge")]
pub(super) use device::presentation as compositor_presentation;

/// A backing store is rarely more than a handful; this only bounds a resize's leftovers.
const KEPT_BUFFERS: usize = 32;

/// The globals the page surfaces need, bound on the windows' connection.
struct Presenter {
    conn: Connection,
    queue: QueueHandle<State>,
    compositor: WlCompositor,
    viewporter: WpViewporter,
    dmabuf: ZwpLinuxDmabufV1,
}

static PRESENTER: OnceLock<Option<Presenter>> = OnceLock::new();

/// The page colour, which Rune fills each window with under its pages
/// (`WaylandSurface::backdrop`): where a page leaves its place uncovered, as while Hyprland
/// animates the window's size or a frame for a smaller size waits for the next, the page colour
/// shows instead of the desktop. Every window has the same appearance, so one colour serves them
/// all. Linux windows are never translucent, so nothing needs to show through the chrome.
static BACKDROP: Mutex<Option<elaris_ui::Color>> = Mutex::new(None);

/// Records the page's colour. The view calls it as it builds, because only the view knows the
/// system's appearance.
pub(crate) fn note_page(page: elaris_ui::Color) {
    *BACKDROP.lock().unwrap_or_else(PoisonError::into_inner) = Some(page);
}

/// Whether Elaris runs under Wayland, as winit decides it: with a compositor to connect to. The
/// variables alone aren't enough, since a stale `WAYLAND_DISPLAY` makes winit use X11, where frames
/// can't show in subsurfaces, so the connection is tried once.
pub(crate) fn session() -> bool {
    static SESSION: OnceLock<bool> = OnceLock::new();
    *SESSION.get_or_init(|| {
        // A handed-over socket is used up by connecting, so it is trusted as it is.
        if std::env::var_os("WAYLAND_SOCKET").is_some() {
            return true;
        }
        std::env::var_os("WAYLAND_DISPLAY").is_some() && Connection::connect_to_env().is_ok()
    })
}

/// Starts showing page frames on `display`, the windows' `wl_display`. Only the first call does
/// anything; without the protocols it needs, frames go through Rune as before.
///
/// # Safety
/// `display` is the live `wl_display` of every window Elaris opens, which outlives them.
unsafe fn start(display: NonNull<c_void>) {
    PRESENTER.get_or_init(|| {
        // SAFETY: the caller promises a `wl_display` that outlives the windows; a foreign
        // backend never closes it.
        let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let handle = queue.handle();
        let compositor = globals
            .bind::<WlCompositor, _, _>(&handle, 4..=6, ())
            .ok()?;
        let _subcompositor = globals
            .bind::<WlSubcompositor, _, _>(&handle, 1..=1, ())
            .ok()?;
        _subcompositor.destroy();
        let viewporter = globals
            .bind::<WpViewporter, _, _>(&handle, 1..=1, ())
            .ok()?;
        let dmabuf = globals
            .bind::<ZwpLinuxDmabufV1, _, _>(&handle, 3..=3, ())
            .ok()?;
        std::thread::Builder::new()
            .name("elaris-wayland".to_owned())
            .spawn(move || while queue.blocking_dispatch(&mut State).is_ok() {})
            .ok()?;
        Some(Presenter {
            conn,
            queue: handle,
            compositor,
            viewporter,
            dmabuf,
        })
    });
}

/// Starts showing page frames on `window`'s display, if it is a Wayland one.
pub(crate) fn start_for(window: &elaris_ui::WindowHandle) {
    let display = window.with_raw_display_handle(|handle| match handle.as_raw() {
        elaris_ui::raw_window_handle::RawDisplayHandle::Wayland(display) => Some(display.display),
        _ => None,
    });
    if let Ok(Some(display)) = display {
        // SAFETY: winit owns the `wl_display` for the event loop, which outlives every window.
        unsafe { start(display) };
    }
}

/// Whether page frames can show in subsurfaces.
pub(crate) fn available() -> bool {
    PRESENTER.get().is_some_and(Option::is_some)
}

/// A dmabuf's buffer, made once for the backing store it belongs to.
enum Made {
    Pending,
    Ready(WlBuffer),
    Failed,
}

struct Buffer {
    key: BufferKey,
    made: Mutex<Made>,
    page: Weak<Page>,
    source: Arc<Source>,
}

struct Source {
    fd: OwnedFd,
    offset: u32,
    stride: u32,
    modifier: u64,
    format: u32,
    size: [u32; 2],
}

impl Buffer {
    /// A distinct protocol object gives a remap its own release event. The params are
    /// already known to import successfully; the bound dmabuf version 3 has create_immed.
    fn duplicate(self: &Arc<Self>, presenter: &Presenter) -> (Arc<Self>, WlBuffer) {
        let buffer = Arc::new(Self {
            key: self.key,
            made: Mutex::new(Made::Pending),
            page: self.page.clone(),
            source: self.source.clone(),
        });
        let params = parameters(presenter, &buffer);
        let data = BufferData::default();
        let _ = data.0.set(Arc::downgrade(&buffer));
        let [width, height] = buffer.source.size;
        let proxy = params.create_immed(
            width as i32,
            height as i32,
            buffer.source.format,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &presenter.queue,
            data,
        );
        params.destroy();
        *buffer.made.lock().unwrap_or_else(PoisonError::into_inner) = Made::Ready(proxy.clone());
        (buffer, proxy)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if let Made::Ready(buffer) = self.made.get_mut().unwrap_or_else(PoisonError::into_inner) {
            buffer.destroy();
            if let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) {
                let _ = presenter.conn.flush();
            }
        }
    }
}

/// A backing store's identity, allocation size, offset, stride, modifier and format.
pub(super) type BufferKey = (i32, u64, u64, [u32; 2], u32, u32, u64, u32);

/// Where a frame was shown, and what follows from that.
pub(super) enum Presented {
    /// It is on its way to the screen.
    Shown,
    /// Its buffer is still being made; the engine is woken to show it again once it is.
    Pending,
    /// The compositor can't show it; frames go through Rune instead.
    Failed,
}

/// One frame to show: its backing store's dmabuf, and how it lies there.
pub(super) struct Frame<'a> {
    pub(super) key: BufferKey,
    pub(super) fd: &'a OwnedFd,
    pub(super) offset: u32,
    pub(super) stride: u32,
    pub(super) modifier: u64,
    pub(super) format: u32,
    /// The dmabuf's own size; the frame is its top-left `width` x `height`.
    pub(super) buffer_size: [u32; 2],
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) scale: f64,
    pub(super) serial: u64,
}

/// What the compositor holds of a page's buffers, which says which frames are done with.
#[derive(Default)]
struct Held {
    /// Each wl_buffer object attached and not yet released, with the frame it holds.
    buffers: HashMap<usize, Attachment>,
    /// The newest frame attached.
    newest: u64,
    /// The buffer attached last, while the surface shows it.
    current: Option<Current>,
    /// The size of the page's place, in the window's logical pixels, once Rune has placed it.
    place: Option<(i32, i32)>,
    mapped: bool,
}

struct Attachment {
    serial: u64,
    buffer: Arc<Buffer>,
}

/// The buffer on screen, and how its frame lies in it.
struct Current {
    serial: u64,
    buffer: WlBuffer,
    owner: Arc<Buffer>,
    size: [u32; 2],
    scale: f64,
}

impl Held {
    fn attach(&mut self, buffer: Arc<Buffer>, serial: u64) {
        self.buffers
            .insert(Arc::as_ptr(&buffer) as usize, Attachment { serial, buffer });
        self.mapped = true;
    }

    fn can_reattach(&self, buffer: &Arc<Buffer>) -> bool {
        !self.buffers.contains_key(&(Arc::as_ptr(buffer) as usize))
    }
}

/// The part of a `size` frame at `scale` that shows in a place: the source rectangle's size in
/// buffer pixels, and the size it shows at, in logical pixels. The frame is cut where it is bigger
/// than the place and never stretched where it is smaller.
fn crop([width, height]: [u32; 2], scale: f64, place: Option<(i32, i32)>) -> ([f64; 2], [i32; 2]) {
    let scale = scale.max(f64::EPSILON);
    let fit = |pixels: u32, room: Option<i32>| {
        let logical = ((f64::from(pixels) / scale).round() as i32).max(1);
        let shown = room.map_or(logical, |room| room.clamp(1, logical));
        ((f64::from(shown) * scale).min(f64::from(pixels)), shown)
    };
    let (source_width, shown_width) = fit(width, place.map(|(w, _)| w));
    let (source_height, shown_height) = fit(height, place.map(|(_, h)| h));
    ([source_width, source_height], [shown_width, shown_height])
}

/// What the page's buffers report to: shared by the surface and the buffers' events.
struct Page {
    held: Mutex<Held>,
    /// The newest frame serial the compositor has finished with: every older frame is off screen.
    completion: Arc<super::gpu::Completion>,
    /// Wakes the engine thread when a frame is done with, or a buffer is made.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Page {
    fn released(&self, buffer: &Arc<Buffer>) {
        let completed = self.completion.completed();
        {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            held.buffers.remove(&(Arc::as_ptr(buffer) as usize));
            // The frame on screen is in a buffer the compositor holds, so every frame before the
            // oldest one it holds is done with.
            let done = match held
                .buffers
                .values()
                .map(|attachment| attachment.serial)
                .min()
            {
                Some(oldest) => oldest.saturating_sub(1),
                None => held.newest,
            };
            self.completion.wayland_finished(done);
        }
        if self.completion.completed() > completed {
            (self.wake)();
        }
    }
}

/// A tab's surface for its frames, with the buffers made for its backing stores.
pub(super) struct PageSurface {
    failed: std::sync::atomic::AtomicBool,
    surface: WlSurface,
    viewport: WpViewport,
    buffers: Mutex<HashMap<BufferKey, Arc<Buffer>>>,
    page: Arc<Page>,
}

impl PageSurface {
    pub(super) fn buffer_pending(&self, key: BufferKey) -> bool {
        self.buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .is_some_and(|buffer| {
                matches!(
                    *buffer.made.lock().unwrap_or_else(PoisonError::into_inner),
                    Made::Pending
                )
            })
    }

    /// None until `start` found what it needs.
    pub(super) fn new(
        completion: Arc<super::gpu::Completion>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Arc<Self>> {
        let presenter = PRESENTER.get()?.as_ref()?;
        let surface = presenter.compositor.create_surface(&presenter.queue, ());
        let viewport = presenter
            .viewporter
            .get_viewport(&surface, &presenter.queue, ());
        // The page takes no input itself: Rune's window, above it, routes it.
        let region = presenter.compositor.create_region(&presenter.queue, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        Some(Arc::new(Self {
            failed: std::sync::atomic::AtomicBool::new(false),
            surface,
            viewport,
            buffers: Mutex::default(),
            page: Arc::new(Page {
                held: Mutex::default(),
                completion,
                wake,
            }),
        }))
    }

    /// The handle Rune shows this surface by.
    pub(super) fn handle(self: &Arc<Self>) -> Option<WaylandSurface> {
        let pointer = NonNull::new(self.surface.id().as_ptr().cast::<c_void>())?;
        let keep: Arc<dyn std::any::Any + Send + Sync> = self.clone();
        let this = Arc::downgrade(self);
        let unmap = Arc::downgrade(self);
        let failed = Arc::downgrade(self);
        // SAFETY: the pointer is this surface's live `wl_surface` proxy, on the windows'
        // connection, and `keep` keeps it alive.
        let handle = unsafe { WaylandSurface::new(pointer, keep) }
            .on_resize(move |width, height| {
                if let Some(this) = this.upgrade() {
                    this.resize((width, height));
                }
            })
            .on_unmap(move || {
                if let Some(this) = unmap.upgrade() {
                    this.unmap();
                }
            })
            .backdrop(|| *BACKDROP.lock().unwrap_or_else(PoisonError::into_inner))
            .on_failure(move || {
                if let Some(this) = failed.upgrade()
                    && !this.failed.swap(true, std::sync::atomic::Ordering::AcqRel)
                {
                    (this.page.wake)();
                }
            });
        Some(handle)
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Attaches `frame` and commits it.
    pub(super) fn present(&self, frame: &Frame<'_>) -> Presented {
        if self.failed() {
            return Presented::Failed;
        }
        let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) else {
            return Presented::Failed;
        };
        let buffer = {
            let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
            match buffers.get(&frame.key) {
                Some(buffer) => Arc::clone(buffer),
                None => {
                    if buffers.len() >= KEPT_BUFFERS {
                        self.forget_unheld(&mut buffers);
                    }
                    let Ok(fd) = frame.fd.try_clone() else {
                        return Presented::Failed;
                    };
                    let (format, modifier) = buffer_format(frame.format, frame.modifier);
                    let buffer = Arc::new(Buffer {
                        key: frame.key,
                        made: Mutex::new(Made::Pending),
                        page: Arc::downgrade(&self.page),
                        source: Arc::new(Source {
                            fd,
                            offset: frame.offset,
                            stride: frame.stride,
                            modifier,
                            format,
                            size: frame.buffer_size,
                        }),
                    });
                    let params = parameters(presenter, &buffer);
                    params.create(
                        frame.buffer_size[0] as i32,
                        frame.buffer_size[1] as i32,
                        buffer.source.format,
                        zwp_linux_buffer_params_v1::Flags::empty(),
                    );
                    let _ = presenter.conn.flush();
                    buffers.insert(frame.key, buffer);
                    return Presented::Pending;
                }
            }
        };
        let made = buffer.made.lock().unwrap_or_else(PoisonError::into_inner);
        let wl_buffer = match &*made {
            Made::Pending => return Presented::Pending,
            Made::Failed => return Presented::Failed,
            Made::Ready(wl_buffer) => wl_buffer,
        };
        // Held until the commit, so `resize` can't commit this surface halfway through.
        let mut held = self
            .page
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !held.can_reattach(&buffer) {
            return Presented::Pending;
        }
        if !self.page.completion.display(frame.serial) {
            return Presented::Pending;
        }
        held.attach(buffer.clone(), frame.serial);
        held.newest = frame.serial;
        self.page.completion.wayland_submitted(frame.serial);
        let current = Current {
            serial: frame.serial,
            buffer: wl_buffer.clone(),
            owner: buffer.clone(),
            size: [frame.width, frame.height],
            scale: frame.scale,
        };
        self.surface.attach(Some(&current.buffer), 0, 0);
        self.show(&current, held.place);
        held.current = Some(current);
        self.surface.commit();
        drop(held);
        drop(made);
        if presenter.conn.flush().is_err() {
            return Presented::Failed;
        }
        Presented::Shown
    }

    /// Shows nothing, so the compositor lets go of the buffer on show: the frames go to Rune now.
    pub(super) fn detach(&self) {
        let mut held = self
            .page
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        held.current = None;
        held.mapped = false;
        self.surface.attach(None, 0, 0);
        self.surface.commit();
        drop(held);
        if let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) {
            let _ = presenter.conn.flush();
        }
    }

    /// Cuts `current` to `place`, for the caller to commit without reattaching its buffer.
    fn show(&self, current: &Current, place: Option<(i32, i32)>) {
        let ([source_width, source_height], [width, height]) =
            crop(current.size, current.scale, place);
        self.surface
            .damage_buffer(0, 0, current.size[0] as i32, current.size[1] as i32);
        self.viewport
            .set_source(0.0, 0.0, source_width, source_height);
        self.viewport.set_destination(width, height);
    }

    /// Cuts the frame on screen to the page's new place and commits it, for Rune's window commit
    /// to apply (`WaylandSurface::on_resize`). Viewport state applies on commit without a new
    /// attach. Only a surface Rune unmapped needs its buffer attached again.
    fn resize(&self, place: (i32, i32)) {
        let mut held = self
            .page
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        held.place = Some(place);
        if let Some(mut current) = held.current.take() {
            if !held.mapped {
                if !held.can_reattach(&current.owner) {
                    let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) else {
                        return;
                    };
                    let (buffer, proxy) = current.owner.duplicate(presenter);
                    current.buffer = proxy;
                    current.owner = buffer;
                }
                held.attach(current.owner.clone(), current.serial);
                self.page.completion.wayland_submitted(current.serial);
                self.surface.attach(Some(&current.buffer), 0, 0);
            }
            self.show(&current, Some(place));
            held.current = Some(current);
        }
        self.surface.commit();
        drop(held);
        if let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) {
            let _ = presenter.conn.flush();
        }
    }

    /// Unmaps under the same lock as presentation and remembers that showing needs an attach.
    fn unmap(&self) {
        let mut held = self
            .page
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        held.mapped = false;
        self.surface.attach(None, 0, 0);
        self.surface.commit();
    }

    /// Lets go of the buffers the compositor no longer holds, but the last one shown.
    fn forget_unheld(&self, buffers: &mut HashMap<BufferKey, Arc<Buffer>>) {
        let held = self
            .page
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let current = held.current.as_ref().map(|current| current.owner.key);
        buffers.retain(|key, _| {
            held.buffers.values().any(|held| held.buffer.key == *key) || current == Some(*key)
        });
    }
}

impl Drop for PageSurface {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.surface.destroy();
        if let Some(presenter) = PRESENTER.get().and_then(Option::as_ref) {
            let _ = presenter.conn.flush();
        }
    }
}

fn buffer_format(format: u32, modifier: u64) -> (u32, u64) {
    // Match the opaque fourcc selected in feedback. Preserve the old import when the
    // compositor didn't provide applicable feedback; Rune still receives the original format.
    #[cfg(feature = "ladybird-bridge")]
    {
        compositor_presentation()
            .filter(|feedback| !feedback.modifiers.is_empty())
            .filter(|_| format == u32::from_le_bytes(*b"AR24"))
            .map_or((format, modifier), |feedback| {
                (
                    device::XRGB8888,
                    device::import_modifier(modifier, &feedback.modifiers),
                )
            })
    }
    #[cfg(not(feature = "ladybird-bridge"))]
    {
        (format, modifier)
    }
}

/// The params for another wl_buffer object over the same backing store.
fn parameters(presenter: &Presenter, buffer: &Arc<Buffer>) -> ZwpLinuxBufferParamsV1 {
    let params = presenter
        .dmabuf
        .create_params(&presenter.queue, buffer.clone());
    let source = &buffer.source;
    let modifier = source.modifier;
    params.add(
        source.fd.as_fd(),
        0,
        source.offset,
        source.stride,
        (modifier >> 32) as u32,
        modifier as u32,
    );
    params
}

/// The dispatch thread's state: everything it needs is in the objects' own data.
struct State;

/// A buffer's data: the backing store it shows, set once it is made.
#[derive(Default)]
struct BufferData(OnceLock<Weak<Buffer>>);

impl Dispatch<ZwpLinuxBufferParamsV1, Arc<Buffer>> for State {
    fn event(
        _: &mut Self,
        params: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        buffer: &Arc<Buffer>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let made = match event {
            zwp_linux_buffer_params_v1::Event::Created { buffer: wl_buffer } => {
                if let Some(data) = wl_buffer.data::<BufferData>() {
                    let _ = data.0.set(Arc::downgrade(buffer));
                }
                Made::Ready(wl_buffer)
            }
            zwp_linux_buffer_params_v1::Event::Failed => {
                eprintln!("Elaris: the compositor can't show a page's frames; Rune draws them");
                Made::Failed
            }
            _ => return,
        };
        params.destroy();
        *buffer.made.lock().unwrap_or_else(PoisonError::into_inner) = made;
        if let Some(page) = buffer.page.upgrade() {
            (page.wake)();
        }
    }

    wayland_client::event_created_child!(State, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, BufferData::default()),
    ]);
}

impl Dispatch<WlBuffer, BufferData> for State {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        event: wl_buffer::Event,
        data: &BufferData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event
            && let Some(buffer) = data.0.get().and_then(Weak::upgrade)
            && let Some(page) = buffer.page.upgrade()
        {
            page.released(&buffer);
        }
    }
}

/// Objects whose events carry nothing the surfaces need.
macro_rules! ignore_events {
    ($($proxy:ty),*) => {$(
        impl Dispatch<$proxy, ()> for State {
            fn event(
                _: &mut Self,
                _: &$proxy,
                _: <$proxy as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

ignore_events!(
    WlCompositor,
    WlSubcompositor,
    WlSurface,
    WpViewporter,
    WpViewport,
    ZwpLinuxDmabufV1,
    wayland_client::protocol::wl_region::WlRegion
);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::crop;

    #[test]
    fn remapping_uses_separate_buffer_holds_for_the_same_store() {
        use super::*;
        let key = (1, 2, 3, [800, 600], 0, 3200, 0, 0);
        let completion = Arc::new(super::super::gpu::Completion::default());
        let page = Arc::new(Page {
            held: Mutex::default(),
            completion: completion.clone(),
            wake: Arc::new(|| {}),
        });
        let source = Arc::new(Source {
            fd: std::fs::File::open("/dev/null").unwrap().into(),
            offset: 0,
            stride: 3200,
            modifier: 0,
            format: 0,
            size: [800, 600],
        });
        let make_buffer = || {
            Arc::new(Buffer {
                key,
                made: Mutex::new(Made::Pending),
                page: Arc::downgrade(&page),
                source: source.clone(),
            })
        };
        let first = make_buffer();
        let remapped = make_buffer();
        assert!(completion.display(7));
        completion.wayland_submitted(7);
        {
            let mut held = page.held.lock().unwrap();
            held.attach(first.clone(), 7);
            held.newest = 7;
            assert!(!held.can_reattach(&first));
        }
        // Hide and show before the old release is dispatched. The new attachment must
        // survive that queued release even after another frame replaces the display pin.
        completion.wayland_submitted(7);
        {
            let mut held = page.held.lock().unwrap();
            held.mapped = false;
            assert!(held.can_reattach(&remapped));
            held.attach(remapped.clone(), 7);
            assert!(!held.can_reattach(&remapped));
        }
        assert!(completion.display(8));
        assert_eq!(completion.completed(), 6);
        page.released(&first);
        assert!(page.held.lock().unwrap().can_reattach(&first));
        assert!(!page.held.lock().unwrap().can_reattach(&remapped));
        assert_eq!(completion.completed(), 6);
        page.released(&remapped);
        assert!(page.held.lock().unwrap().can_reattach(&remapped));
        assert_eq!(completion.completed(), 7);
    }

    #[test]
    fn frames_show_at_their_own_size() {
        // A frame wider than its place loses its right edge, inside the buffer.
        assert_eq!(
            crop([1600, 900], 2.0, Some((600, 450))),
            ([1200.0, 900.0], [600, 450])
        );
        // A frame smaller than its place keeps its size, so the page doesn't jump in scale when
        // the next frame comes.
        assert_eq!(
            crop([1000, 900], 2.0, Some((800, 600))),
            ([1000.0, 900.0], [500, 450])
        );
        // Each side on its own: cut across, left short down.
        assert_eq!(
            crop([1600, 900], 2.0, Some((600, 600))),
            ([1200.0, 900.0], [600, 450])
        );
        // At a fractional scale the source never runs past the buffer.
        let ([width, _], _) = crop([1001, 10], 1.25, Some((2000, 10)));
        assert!(width <= 1001.0);
        // Before Rune places the page, the whole frame shows.
        assert_eq!(crop([800, 600], 1.0, None), ([800.0, 600.0], [800, 600]));
    }
}
