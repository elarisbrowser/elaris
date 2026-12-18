// SPDX-License-Identifier: GPL-3.0-only

//! Native macOS application menus, dispatched into Elaris's shared browser actions.

mod construct;
mod dispatch;
mod items;
mod quit;
mod state;
mod target;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use objc2_05::rc::Retained;
use objc2_05::runtime::ProtocolObject;
use objc2_app_kit_02::{NSMenuDelegate, NSMenuItem};
use objc2_foundation_02::NSString;

use self::state::MenuState;
use crate::app::AppState;

pub(crate) use self::construct::{apply_key_equivalents, install};
pub(crate) use self::quit::{quit_cancelled, quit_window_approved};
#[cfg_attr(elaris_ui = "linux", allow(unused_imports))]
pub(crate) use self::window::refresh;
pub(crate) use self::window::{register_window, set_active_window, unregister_window};

thread_local! {
    static MENU_ITEMS: RefCell<Vec<Retained<NSMenuItem>>> = const { RefCell::new(Vec::new()) };
    static MENU_TARGET: RefCell<Option<Retained<ProtocolObject<dyn NSMenuDelegate>>>> = const { RefCell::new(None) };
    static FULL_SCREEN_ITEM: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
    static MENU_STATE: RefCell<Option<MenuState>> = const { RefCell::new(None) };
    static APP_HANDLES: RefCell<HashMap<u64, elaris_ui::AppHandle<AppState>>> = RefCell::new(HashMap::new());
    #[cfg(feature = "sparkle")]
    static ACTIVE_DOWNLOAD_COUNTS: RefCell<HashMap<u64, usize>> = RefCell::new(HashMap::new());
    static OPEN_TAB_COUNTS: RefCell<HashMap<u64, usize>> = RefCell::new(HashMap::new());
    static ACTIVE_WINDOW: Cell<Option<u64>> = const { Cell::new(None) };
    /// Shortcut items show no keys while Settings records a new chord.
    static KEYS_PAUSED: Cell<bool> = const { Cell::new(false) };
    /// Every other item's key, kept while paused: Quit, Hide, Minimize, the Edit keys and more.
    static PAUSED_KEYS: RefCell<Vec<(Retained<NSMenuItem>, Retained<NSString>)>> = const { RefCell::new(Vec::new()) };
    /// Windows whose pages have not yet agreed to unload for a pending quit.
    static QUIT_PENDING: RefCell<Option<HashSet<u64>>> = const { RefCell::new(None) };
    /// Lets the final `tx.quit()` through after the user and every page approved.
    static QUIT_CONFIRMED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(all(elaris_ui = "macos", debug_assertions))]
pub(super) fn activate_webkit_pane(owner: u64, id: crate::tab::TabId) {
    if let Some(handle) = APP_HANDLES.with(|handles| handles.borrow().get(&owner).cloned()) {
        handle.update(move |state, _| {
            if state.browser.visible_tabs().contains(&Some(id))
                && state.browser.active_tab().is_none_or(|tab| tab.id() != id)
                && state.browser.tab(id).is_some_and(|tab| {
                    super::webkit_experiment::owns_tab(state, tab)
                })
            {
                state.activate(id);
            }
        });
    }
}

#[cfg(all(elaris_ui = "macos", debug_assertions))]
pub(super) fn dispatch_webkit_shortcut(
    owner: u64,
    shortcut: crate::shortcuts::Shortcut,
    repeat: bool,
) -> bool {
    let handle = APP_HANDLES.with(|handles| handles.borrow().get(&owner).cloned());
    let Some(handle) = handle else { return false };
    handle.update(move |state, tx| {
        if state
            .browser
            .active_tab()
            .is_some_and(|tab| super::webkit_experiment::owns_tab(state, tab))
            && state.shortcut_recorder.recording.is_none()
        {
            crate::shortcuts::dispatch_with_repeat(state, shortcut, repeat, tx);
        }
    });
    true
}

#[cfg(all(elaris_ui = "macos", debug_assertions))]
pub(super) fn hover_webkit_grip(owner: u64, id: crate::tab::TabId, near_top: bool) {
    if let Some(handle) = APP_HANDLES.with(|handles| handles.borrow().get(&owner).cloned()) {
        handle.update(move |state, tx| {
            let Some(side) = state.browser.visible_tabs().iter().position(|tab| *tab == Some(id)) else {
                return;
            };
            if crate::ui::viewport::track_grip(state, side, near_top.then_some(0.0)) {
                tx.animated();
            } else {
                tx.live_only();
            }
        });
    }
}

#[cfg(all(elaris_ui = "macos", debug_assertions))]
pub(super) fn open_webkit_menu(
    owner: u64,
    id: crate::tab::TabId,
    point: elaris_ui::PointerPress,
    info: super::webkit_experiment::Context,
) {
    if let Some(handle) = APP_HANDLES.with(|handles| handles.borrow().get(&owner).cloned()) {
        handle.update(move |state, tx| {
            if state.omnibox.open
                || !state.browser.visible_tabs().contains(&Some(id))
                || !state.browser.tab(id).is_some_and(|tab| super::webkit_experiment::owns_tab(state, tab))
            {
                return;
            }
            state.activate(id);
            state.dismiss_context_menu();
            state.dismiss_page_menu();
            state.page_menu.open_webkit(id, point, info);
            tx.animated();
        });
    }
}

#[cfg(all(elaris_ui = "macos", debug_assertions))]
pub(super) fn report_webkit_error(owner: u64, message: String) {
    if let Some(handle) = APP_HANDLES.with(|handles| handles.borrow().get(&owner).cloned()) {
        handle.update(move |state, tx| {
            state.address_error = Some(message);
            tx.animated();
        });
    }
}
