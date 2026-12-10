// SPDX-License-Identifier: GPL-3.0-only

//! Temporary extension action views hosted by Elaris UI's anchored overlay surface.
//!
//! The overlay owns no extension runtime: it displays one short-lived Ladybird view and closes
//! that view after dismissal. The extension's worker and storage remain owned by the engine.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use elaris::ladybird::{Edit, MouseKind};
#[cfg(not(target_os = "macos"))]
use elaris_ui::OverlayPlacement;
use elaris_ui::{
    App, Cx, El, Ime, Key, OverlayHandle, OverlayInput, OverlayOptions, OverlaySpec, Phase,
    SurfaceFit, Tx, el,
};
#[cfg(target_os = "macos")]
use elaris_ui::{ColorScheme, NativePopover, PopoverEdge};

use crate::app::AppState;
use crate::engine::{Command, Engine, Surface, ViewCommand};
use crate::tab::TabId;

const MIN_WIDTH: f32 = 320.0;
const MIN_HEIGHT: f32 = 120.0;
const MAX_WIDTH: f32 = 800.0;
const MAX_HEIGHT: f32 = 600.0;
const RADIUS: f32 = 10.0;

type AnchorMap = HashMap<(u64, String), [f32; 4]>;

static ANCHORS: LazyLock<Mutex<AnchorMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct PopupSizeReports {
    active: HashSet<TabId>,
    pending: HashMap<TabId, (i32, i32)>,
}

static POPUP_SIZE_REPORTS: LazyLock<Mutex<PopupSizeReports>> =
    LazyLock::new(|| Mutex::new(PopupSizeReports::default()));

fn anchors() -> MutexGuard<'static, AnchorMap> {
    ANCHORS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records toolbar geometry in the same screen-point coordinate space used by Elaris UI overlays.
pub(crate) fn remember_anchor(window: u64, extension: &str, rect: [f32; 4]) {
    anchors().insert((window, extension.to_owned()), rect);
    let active =
        OPEN_ANCHORS.with_borrow(|open| open.get(&window).is_some_and(|key| key == extension));
    if active && let Some(host) = HOSTS.with_borrow(|hosts| hosts.get(&window).cloned()) {
        let size = POPUP_SIZES_BY_WINDOW
            .with_borrow(|sizes| sizes.get(&window).copied())
            .unwrap_or((MIN_WIDTH, MIN_HEIGHT));
        if !place(&host, window, rect, size) {
            host.hide();
        }
    }
}

/// Records the Extensions menu trigger as the fallback anchor for actions opened from that menu.
pub(crate) fn remember_menu_anchor(window: u64, rect: [f32; 4]) {
    remember_anchor(window, "*", rect);
}

struct Popup {
    engine: Engine,
    id: TabId,
    surface: Surface,
    owner: u64,
    generation: u64,
    scale: f32,
    width: f32,
    height: f32,
    anchor_rect: [f32; 4],
    held_buttons: i32,
}

impl Drop for Popup {
    fn drop(&mut self) {
        let mut reports = POPUP_SIZE_REPORTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        reports.active.remove(&self.id);
        reports.pending.remove(&self.id);
        drop(reports);
        self.engine.send(Command::Close(self.id));
        self.id.release();
    }
}

#[derive(Default)]
struct PopupState {
    popup: Option<Popup>,
    lifecycle: PopupLifecycle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DismissReason {
    Escape,
    OutsideClick,
    FocusLost,
    WindowClosed,
}

#[derive(Default)]
struct PopupLifecycle {
    generation: Option<u64>,
    restore_focus: bool,
    dismissal_requested: bool,
}

impl PopupLifecycle {
    fn opened(&mut self, generation: u64) {
        self.generation = Some(generation);
        self.restore_focus = true;
        self.dismissal_requested = false;
    }

    fn request_dismissal(&mut self, reason: DismissReason) {
        if self.generation.is_none() {
            return;
        }
        if !self.dismissal_requested {
            self.restore_focus = reason == DismissReason::Escape;
            self.dismissal_requested = true;
        }
    }

    fn finish(&mut self, generation: u64) -> Option<bool> {
        if self.generation != Some(generation) {
            return None;
        }
        self.generation = None;
        self.dismissal_requested = false;
        Some(std::mem::replace(&mut self.restore_focus, true))
    }
}

thread_local! {
    static HOSTS: RefCell<HashMap<u64, OverlayHandle<PopupState>>> = RefCell::new(HashMap::new());
    static PENDING_HOSTS: RefCell<VecDeque<OverlayHandle<PopupState>>> = const { RefCell::new(VecDeque::new()) };
    static OPEN_POPUPS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
    static OPEN_ANCHORS: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
    static POPUP_SIZES_BY_WINDOW: RefCell<HashMap<u64, (f32, f32)>> = RefCell::new(HashMap::new());
}

static NEXT_SHOW: AtomicU64 = AtomicU64::new(0);

/// Installs one shared overlay host. Platform backends provide AppKit `NSPopover` on macOS and
/// Elaris UI's anchored overlay window on Linux and Windows.
pub(crate) fn install(app: &mut App<AppState>) {
    if !crate::browser_extensions::enabled() {
        return;
    }
    let options = OverlayOptions {
        input: OverlayInput::All,
        keys: elaris_ui::KeyPolicy::OnDemand,
        ..OverlayOptions::default()
    };
    let spec = OverlaySpec::new("Elaris extension action", (MIN_WIDTH, MIN_HEIGHT), view)
        .options(options)
        .max_size((800.0, 600.0))
        .animate_reveal()
        .on_key(on_key)
        .on_focus(on_focus)
        .on_ime(on_ime)
        .poll(poll)
        .outside("elaris-extension-action", outside_press);
    let handle = app.overlay(spec, PopupState::default());
    PENDING_HOSTS.with_borrow_mut(|hosts| hosts.push_back(handle));
}

/// Associates the overlay installed for this app with its browser window once the state exists.
pub(crate) fn register(owner: u64) {
    PENDING_HOSTS.with_borrow_mut(|pending| {
        if let Some(handle) = pending.pop_front() {
            HOSTS.with_borrow_mut(|hosts| {
                hosts.insert(owner, handle);
            });
        }
    });
}

/// Closes and forgets the overlay when its browser window closes.
pub(crate) fn unregister(owner: u64) {
    OPEN_POPUPS.with_borrow_mut(|open| {
        open.remove(&owner);
    });
    OPEN_ANCHORS.with_borrow_mut(|open| {
        open.remove(&owner);
    });
    POPUP_SIZES_BY_WINDOW.with_borrow_mut(|sizes| {
        sizes.remove(&owner);
    });
    anchors().retain(|(window, _), _| *window != owner);
    let handle = HOSTS.with_borrow_mut(|hosts| hosts.remove(&owner));
    if let Some(handle) = handle {
        handle.hide();
    }
}

pub(crate) struct OpenRequest {
    pub(crate) engine: Engine,
    pub(crate) owner: u64,
    pub(crate) id: TabId,
    pub(crate) surface: Surface,
    pub(crate) private: bool,
    pub(crate) anchor_key: String,
    pub(crate) display: elaris::ladybird::DisplayMetadata,
    pub(crate) url: String,
    pub(crate) anchor_rect: [f32; 4],
}

/// Opens the extension's own popup URL as a temporary view. The caller validates its extension,
/// current tab, privacy grant and user activation before entering this function.
pub(crate) fn open(request: OpenRequest) -> bool {
    let OpenRequest {
        engine,
        owner,
        id,
        surface,
        private,
        anchor_key,
        display,
        url,
        anchor_rect,
    } = request;
    let Some(handle) = HOSTS.with_borrow(|hosts| hosts.get(&owner).cloned()) else {
        id.release();
        return false;
    };
    let scale = crate::app::native_window(owner)
        .and_then(|window| window.scale())
        .map_or(1.0, |scale| scale as f32);
    let show = NEXT_SHOW.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let popup = Popup {
        engine: engine.clone(),
        id,
        surface: surface.clone(),
        owner,
        generation: show,
        scale,
        width: MIN_WIDTH,
        height: MIN_HEIGHT,
        anchor_rect,
        held_buttons: 0,
    };
    POPUP_SIZE_REPORTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .active
        .insert(id);
    POPUP_SIZES_BY_WINDOW.with_borrow_mut(|sizes| {
        sizes.insert(owner, (MIN_WIDTH, MIN_HEIGHT));
    });
    handle.hide();
    handle.resize((MIN_WIDTH, MIN_HEIGHT));
    if !place(&handle, owner, anchor_rect, (MIN_WIDTH, MIN_HEIGHT)) {
        POPUP_SIZES_BY_WINDOW.with_borrow_mut(|sizes| {
            sizes.remove(&owner);
        });
        return false;
    }
    handle.update(move |state, _| {
        state.popup = Some(popup);
        state.lifecycle.opened(show);
    });
    OPEN_POPUPS.with_borrow_mut(|open| {
        open.insert(owner, show);
    });
    OPEN_ANCHORS.with_borrow_mut(|open| {
        open.insert(owner, anchor_key);
    });
    engine.send(Command::Open(id, surface, private, display));
    engine.send(Command::View(
        id,
        ViewCommand::Resize {
            width: (MIN_WIDTH * scale).round() as i32,
            height: (MIN_HEIGHT * scale).round() as i32,
            scale: f64::from(scale),
        },
    ));
    engine.send(Command::View(
        id,
        ViewCommand::ExtensionPopupSizeReporting(true),
    ));
    engine.send(Command::View(id, ViewCommand::Load(url)));
    engine.send(Command::View(id, ViewCommand::Focus(true)));
    handle.show();
    handle.request_keys();
    handle.after_hidden(move |state, _| {
        if state
            .popup
            .as_ref()
            .is_some_and(|popup| popup.generation == show)
            && let Some(popup) = state.popup.take()
        {
            let restore_focus = state.lifecycle.finish(show).unwrap_or(false);
            let current = OPEN_POPUPS.with_borrow(|open| open.get(&popup.owner) == Some(&show));
            if current {
                OPEN_POPUPS.with_borrow_mut(|open| {
                    open.remove(&popup.owner);
                });
                OPEN_ANCHORS.with_borrow_mut(|open| {
                    open.remove(&popup.owner);
                });
                POPUP_SIZES_BY_WINDOW.with_borrow_mut(|sizes| {
                    sizes.remove(&popup.owner);
                });
            }
            if restore_focus && let Some(window) = crate::app::native_window(popup.owner) {
                window.focus();
            }
        }
    });
    true
}

/// Repositions a popup opened from a pinned toolbar button. The extension menu trigger is used
/// when the action is invoked from the Extensions menu.
pub(crate) fn anchor_for(owner: u64, extension: &str) -> Option<([f32; 4], String)> {
    let anchors = anchors();
    anchors
        .get(&(owner, extension.to_owned()))
        .map(|rect| (*rect, extension.to_owned()))
        .or_else(|| {
            anchors
                .get(&(owner, "*".to_owned()))
                .map(|rect| (*rect, "*".to_owned()))
        })
}

/// Dismisses a popup when its browser window is closed.
pub(crate) fn dismiss_for_window(window: u64) {
    if let Some(host) = HOSTS.with_borrow(|hosts| hosts.get(&window).cloned()) {
        host.update(|state, _| {
            state
                .lifecycle
                .request_dismissal(DismissReason::WindowClosed);
        });
        host.hide();
    }
}

pub(crate) fn is_open(window: u64) -> bool {
    OPEN_POPUPS.with_borrow(|open| open.contains_key(&window))
}

/// Delivers a bounded size report only while its dedicated popup view is still active.
#[cfg_attr(not(feature = "ladybird-bridge"), allow(dead_code))]
pub(crate) fn report_size(id: TabId, width: i32, height: i32) {
    if width <= 0 || height <= 0 {
        return;
    }
    let mut reports = POPUP_SIZE_REPORTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if reports.active.contains(&id) {
        reports.pending.insert(id, (width, height));
    }
}

fn place(
    handle: &OverlayHandle<PopupState>,
    _owner: u64,
    anchor: [f32; 4],
    _size: (f32, f32),
) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Some(number) =
            crate::app::native_window(_owner).and_then(|window| window.window_number())
        else {
            return false;
        };
        let native = NativePopover::new(anchor)
            .edge(PopoverEdge::Bottom)
            .scheme(ColorScheme::System)
            .owner_window_number(number);
        handle.set_popover(Some(native));
    }
    #[cfg(not(target_os = "macos"))]
    handle.set_placement(Some(OverlayPlacement::Rect {
        x: anchor[0],
        y: anchor[1] + anchor[3],
        width: _size.0,
        height: _size.1,
    }));
    true
}

fn clamp_reported_size(width: i32, height: i32) -> (f32, f32) {
    (
        (width as f32).clamp(MIN_WIDTH, MAX_WIDTH),
        (height as f32).clamp(MIN_HEIGHT, MAX_HEIGHT),
    )
}

fn view(state: &PopupState, _cx: &mut Cx<PopupState>) -> El {
    let Some(popup) = &state.popup else {
        return el();
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let surface = popup
        .surface
        .gpu
        .as_ref()
        .filter(|gpu| !gpu.shows_bitmap())
        .map(|gpu| {
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .native_surface(gpu.native(), SurfaceFit::Fill)
        });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let surface = surface.unwrap_or_else(|| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels(&popup.surface.pixels)
    });
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let surface = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pixels(&popup.surface.pixels);

    let id = popup.id;
    let scale = popup.scale;
    let width = popup.width;
    let height = popup.height;
    el().key("extension-popup-view")
        .size(width, height)
        .clip_rounded(RADIUS)
        .child(surface)
        .focusable(true)
        .on_drag(move |state: &mut PopupState, drag, tx| {
            let Some(popup) = state.popup.as_mut().filter(|popup| popup.id == id) else {
                return;
            };
            if drag.phase == elaris_ui::Phase::Down {
                tx.focus("extension-popup-view", false);
            }
            let button = crate::input::button_bit(tx.button());
            let kind = match (drag.phase, drag.cancelled()) {
                (Phase::Down, _) => MouseKind::Down,
                (Phase::Move, _) => MouseKind::Move,
                (Phase::Up, true) => MouseKind::Cancel,
                (Phase::Up, false) => MouseKind::Up,
            };
            if kind == MouseKind::Down {
                popup.held_buttons |= button;
            }
            if matches!(kind, MouseKind::Up | MouseKind::Cancel) {
                popup.held_buttons &= !button;
            }
            let changed = if matches!(kind, MouseKind::Down | MouseKind::Up) {
                button
            } else {
                0
            };
            popup.engine.send(Command::View(
                id,
                ViewCommand::Mouse(crate::input::pointer(
                    kind,
                    [drag.x, drag.y],
                    scale,
                    changed,
                    popup.held_buttons,
                    tx.mods(),
                    drag.clicks,
                )),
            ));
        })
        .on_pointer_move_local(move |state: &mut PopupState, pointer, tx| {
            if let Some(popup) = state.popup.as_ref().filter(|popup| popup.id == id) {
                popup.engine.send(Command::View(
                    id,
                    ViewCommand::Mouse(crate::input::pointer(
                        MouseKind::Move,
                        [pointer.x, pointer.y],
                        scale,
                        0,
                        popup.held_buttons,
                        tx.mods(),
                        0,
                    )),
                ));
            }
        })
        .on_hover_change(move |state: &mut PopupState, inside, tx| {
            if !inside && let Some(popup) = state.popup.as_ref().filter(|popup| popup.id == id) {
                popup.engine.send(Command::View(
                    id,
                    ViewCommand::Mouse(crate::input::pointer(
                        MouseKind::Leave,
                        [0.0; 2],
                        scale,
                        0,
                        0,
                        tx.mods(),
                        0,
                    )),
                ));
            }
        })
        .on_wheel(move |state: &mut PopupState, wheel, _| {
            if let Some(popup) = state.popup.as_ref().filter(|popup| popup.id == id) {
                let event = crate::input::wheel(
                    [wheel.x, wheel.y],
                    [wheel.dx, wheel.dy],
                    wheel.precise,
                    crate::input::wheel_phase(wheel.precise, wheel.phase, wheel.momentum),
                    scale,
                );
                popup
                    .engine
                    .send(Command::View(id, ViewCommand::Mouse(event)));
                return true;
            }
            false
        })
        .on_key(move |state: &mut PopupState, event, tx| send_key(state, id, event, true, tx))
        .on_key_up(move |state: &mut PopupState, event, tx| send_key(state, id, event, false, tx))
}

fn send_key(
    state: &mut PopupState,
    id: TabId,
    event: &elaris_ui::KeyEvent,
    pressed: bool,
    _tx: &mut Tx,
) -> bool {
    let Some(key) = crate::input::key(event, pressed, false) else {
        return false;
    };
    let Some(popup) = state.popup.as_ref().filter(|popup| popup.id == id) else {
        return false;
    };
    popup.engine.send(Command::View(id, ViewCommand::Key(key)));
    true
}

fn on_ime(state: &mut PopupState, event: &Ime, _tx: &mut Tx) -> bool {
    let Some(popup) = state.popup.as_ref() else {
        return false;
    };
    let edit = match event {
        Ime::Preedit(text, _, _) => Some(Edit::Mark(text.clone())),
        Ime::Commit(text) => Some(Edit::Commit(text.clone())),
        Ime::Enabled | Ime::Disabled | Ime::Select(_) => None,
    };
    if let Some(edit) = edit {
        popup
            .engine
            .send(Command::View(popup.id, ViewCommand::Edit(edit)));
    }
    true
}

fn poll(state: &mut PopupState, _clock: f64, tx: &mut Tx) -> bool {
    let Some(popup) = state.popup.as_mut() else {
        return false;
    };
    let report = POPUP_SIZE_REPORTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pending
        .remove(&popup.id);
    let mut changed = false;
    if let Some((width, height)) = report {
        let (width, height) = clamp_reported_size(width, height);
        if (popup.width - width).abs() >= 1.0 || (popup.height - height).abs() >= 1.0 {
            popup.width = width;
            popup.height = height;
            let size = (width, height);
            POPUP_SIZES_BY_WINDOW.with_borrow_mut(|sizes| {
                sizes.insert(popup.owner, size);
            });
            if let Some(handle) = HOSTS.with_borrow(|hosts| hosts.get(&popup.owner).cloned()) {
                handle.resize(size);
                if !place(&handle, popup.owner, popup.anchor_rect, size) {
                    handle.hide();
                }
            }
            popup.engine.send(Command::View(
                popup.id,
                ViewCommand::Resize {
                    width: (width * popup.scale).round() as i32,
                    height: (height * popup.scale).round() as i32,
                    scale: f64::from(popup.scale),
                },
            ));
            changed = true;
        }
    }
    let scale = tx.scale();
    if (popup.scale - scale).abs() < f32::EPSILON {
        return changed;
    }
    popup.scale = scale;
    popup.engine.send(Command::View(
        popup.id,
        ViewCommand::Resize {
            width: (popup.width * scale).round() as i32,
            height: (popup.height * scale).round() as i32,
            scale: f64::from(scale),
        },
    ));
    true
}

fn on_key(state: &mut PopupState, event: &elaris_ui::KeyEvent, _tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        state.lifecycle.request_dismissal(DismissReason::Escape);
        hide_current(state);
        return true;
    }
    false
}

fn on_focus(state: &mut PopupState, focused: bool, _tx: &mut Tx) {
    if !focused {
        state.lifecycle.request_dismissal(DismissReason::FocusLost);
        hide_current(state);
    }
}

fn outside_press(state: &mut PopupState, _button: elaris_ui::PointerButton, _tx: &mut Tx) {
    state
        .lifecycle
        .request_dismissal(DismissReason::OutsideClick);
    hide_current(state);
}

fn hide_current(state: &PopupState) {
    if let Some(owner) = state.popup.as_ref().map(|popup| popup.owner)
        && let Some(host) = HOSTS.with_borrow(|hosts| hosts.get(&owner).cloned())
    {
        host.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DismissReason, POPUP_SIZE_REPORTS, PopupLifecycle, clamp_reported_size, report_size,
    };
    use crate::tab::TabId;

    #[test]
    fn popup_document_size_is_clamped_to_supported_bounds() {
        assert_eq!(clamp_reported_size(240, 80), (320.0, 120.0));
        assert_eq!(clamp_reported_size(900, 700), (800.0, 600.0));
        assert_eq!(clamp_reported_size(420, 260), (420.0, 260.0));
    }

    #[test]
    fn stale_popup_size_reports_are_ignored() {
        let id = TabId::next();
        report_size(id, 480, 240);
        assert!(
            !POPUP_SIZE_REPORTS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pending
                .contains_key(&id)
        );
        id.release();
    }

    #[test]
    fn escape_restores_focus_but_outside_dismissal_does_not_steal_it() {
        let mut lifecycle = PopupLifecycle::default();
        lifecycle.opened(1);
        lifecycle.request_dismissal(DismissReason::Escape);
        assert_eq!(lifecycle.finish(1), Some(true));

        lifecycle.opened(2);
        lifecycle.request_dismissal(DismissReason::OutsideClick);
        assert_eq!(lifecycle.finish(2), Some(false));
    }

    #[test]
    fn an_old_hidden_callback_cannot_finish_a_new_popup() {
        let mut lifecycle = PopupLifecycle::default();
        lifecycle.opened(1);
        lifecycle.request_dismissal(DismissReason::OutsideClick);
        lifecycle.opened(2);

        assert_eq!(lifecycle.finish(1), None);
        assert_eq!(lifecycle.finish(2), Some(true));
    }

    #[test]
    fn focus_loss_after_escape_keeps_the_escape_focus_policy() {
        let mut lifecycle = PopupLifecycle::default();
        lifecycle.opened(3);
        lifecycle.request_dismissal(DismissReason::Escape);
        lifecycle.request_dismissal(DismissReason::FocusLost);

        assert_eq!(lifecycle.finish(3), Some(true));
    }
}
