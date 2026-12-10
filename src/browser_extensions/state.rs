// SPDX-License-Identifier: GPL-3.0-only

#![cfg_attr(not(feature = "ladybird-bridge"), allow(dead_code))]

//! What `chrome.tabs` and `chrome.windows` see of the browser, shared between the window threads and the engine thread.
//!
//! Each window publishes a snapshot of its tabs when they change. The engine thread, where extension calls arrive,
//! reads them through `ProcessHost`; what an extension asks the browser to *do* is queued as an [`Action`] for the
//! window that owns the tab, which applies it on its own thread with the browser's ordinary methods. A tab created for
//! an extension gets its ID here, at the call, so the call can answer with it; the window uses that same ID when it
//! opens the tab.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use elaris_extensions::browser::{BrowserEvent, TabInfo};
#[cfg(any(feature = "ladybird-bridge", test))]
use elaris_extensions::browser::{
    BrowserHost, TabCreate, TabUpdate, WindowCreate, WindowInfo, WindowUpdate,
};

/// An enabled extension page the browser can expose in its chrome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtensionEntry {
    pub(crate) id: String,
    pub(crate) generation: u64,
    pub(crate) name: String,
    pub(crate) action_title: Option<String>,
    pub(crate) popup: Option<String>,
    pub(crate) options: Option<String>,
    pub(crate) private_allowed: bool,
    pub(crate) icon: Option<String>,
    pub(crate) icon_data: Option<Arc<[u8]>>,
}

/// What an extension asked a window to do.
// UI-only builds drain the queue but have no engine to populate it.
#[cfg_attr(not(any(feature = "ladybird-bridge", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    OpenPopup {
        extension: String,
        context: u64,
        request: u64,
        tab: u64,
    },
    Create {
        id: u64,
        url: Option<String>,
        active: bool,
    },
    Navigate {
        tab: u64,
        url: String,
    },
    Activate(u64),
    SetMuted {
        tab: u64,
        muted: bool,
    },
    Remove(u64),
    Reload {
        tab: u64,
        bypass_cache: bool,
    },
}

/// One window as it last published itself.
#[derive(Clone, Debug)]
pub(crate) struct WindowSnapshot {
    // Only the engine and routing tests inspect the snapshot's privacy mode.
    #[cfg_attr(not(any(feature = "ladybird-bridge", test)), allow(dead_code))]
    pub(crate) private: bool,
    pub(crate) tabs: Vec<TabInfo>,
}

pub(crate) struct RetiredWindow {
    pub(crate) snapshot: Option<WindowSnapshot>,
    pub(crate) focus_event: Option<BrowserEvent>,
}

#[derive(Default)]
struct Shared {
    extensions: Vec<ExtensionEntry>,
    windows: BTreeMap<u64, WindowSnapshot>,
    actions: BTreeMap<u64, VecDeque<Action>>,
    focused: Option<u64>,
    last_focused: Option<u64>,
    pending_focus_loss: Option<(u64, Instant)>,
    action_gestures: BTreeMap<String, (u64, u64, u64, Instant)>,
    /// IDs handed to extensions for tabs their window has not opened yet.
    reserved: BTreeMap<u64, u64>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    extensions: Vec::new(),
    windows: BTreeMap::new(),
    actions: BTreeMap::new(),
    focused: None,
    last_focused: None,
    pending_focus_loss: None,
    action_gestures: BTreeMap::new(),
    reserved: BTreeMap::new(),
});

#[cfg(any(test, feature = "ladybird-bridge"))]
pub(crate) fn set_extensions(extensions: Vec<ExtensionEntry>) {
    let mut state = shared();
    state.action_gestures.retain(|id, (_, _, generation, _)| {
        extensions
            .iter()
            .any(|extension| extension.id == *id && extension.generation == *generation)
    });
    state.extensions = extensions;
}

pub(crate) fn extensions() -> Vec<ExtensionEntry> {
    shared().extensions.clone()
}

/// Records a short lived, trusted toolbar gesture. The engine thread can consume it when the
/// extension calls `chrome.action.openPopup()` while handling that click.
pub(crate) fn mark_action_gesture(extension: &str, generation: u64, window: u64, tab: u64) {
    shared().action_gestures.insert(
        extension.to_owned(),
        (window, tab, generation, Instant::now()),
    );
}

/// An action popup may open only after a recent browser toolbar invocation. A request consumes
/// the gesture so another context cannot reuse it.
fn consume_action_gesture(extension: &str) -> Option<(u64, u64, u64)> {
    let (window, tab, generation, started) = shared().action_gestures.remove(extension)?;
    (started.elapsed() <= Duration::from_secs(5)).then_some((window, tab, generation))
}

/// Queues the popup request for the window and tab that received the trusted action click,
/// preserving the context and request IDs needed to answer its Promise after the UI opens it.
pub(crate) fn queue_action_popup(
    extension: &str,
    context: u64,
    request: u64,
) -> Result<(), String> {
    let (window, tab, generation) = consume_action_gesture(extension)
        .ok_or("Opening an extension popup requires a recent action click.")?;
    let mut shared = shared();
    if !shared
        .extensions
        .iter()
        .any(|entry| entry.id == extension && entry.generation == generation)
    {
        return Err("The action popup's extension generation has changed.".into());
    }
    if shared.focused != Some(window) || !shared.windows.contains_key(&window) {
        return Err("The action popup's browser window is no longer focused.".into());
    }
    shared
        .actions
        .entry(window)
        .or_default()
        .push_back(Action::OpenPopup {
            extension: extension.to_owned(),
            context,
            request,
            tab,
        });
    Ok(())
}

/// Whether a browser-owned tab ID is visible to this enabled extension.
pub(crate) fn extension_can_access_tab(extension: &str, tab: u64) -> bool {
    let shared = shared();
    let Some(entry) = shared.extensions.iter().find(|entry| entry.id == extension) else {
        return false;
    };
    shared.windows.values().any(|window| {
        window
            .tabs
            .iter()
            .any(|candidate| candidate.id == tab && (!candidate.private || entry.private_allowed))
    })
}

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A window's tabs, as of now.
pub(crate) fn publish(window: u64, snapshot: WindowSnapshot) {
    let mut shared = shared();
    // The tabs it lists are opened, so the IDs reserved for them are spent.
    for tab in &snapshot.tabs {
        shared.reserved.remove(&tab.id);
    }
    shared.windows.insert(window, snapshot);
}

pub(crate) fn focused_event(window: Option<u64>, private: bool) -> Option<BrowserEvent> {
    let mut shared = shared();
    shared.pending_focus_loss = None;
    if shared.focused == window {
        return None;
    }
    shared.focused = window;
    if window.is_some() {
        shared.last_focused = window;
    }
    Some(BrowserEvent::WindowsFocusChanged {
        window_id: window,
        private,
    })
}

/// Defers the no-focused-window event briefly so a switch between Elaris windows reports the new
/// window directly instead of an artificial `WINDOW_ID_NONE` in between.
pub(crate) fn window_blurred(window: u64) {
    let mut shared = shared();
    if shared.focused == Some(window) {
        shared.pending_focus_loss = Some((window, Instant::now()));
    }
}

/// Emits Chrome's `WINDOW_ID_NONE` after focus leaves Elaris rather than another Elaris window.
pub(crate) fn poll_focus_loss() -> Option<BrowserEvent> {
    let mut shared = shared();
    let (window, since) = shared.pending_focus_loss?;
    if since.elapsed() < Duration::from_millis(120) {
        return None;
    }
    shared.pending_focus_loss = None;
    if shared.focused != Some(window) {
        return None;
    }
    shared.focused = None;
    Some(BrowserEvent::WindowsFocusChanged {
        window_id: None,
        private: false,
    })
}

/// Derives Chrome tab events from two trusted snapshots. Sensitive tab fields stay attached to the Rust-owned tab and
/// are redacted by `BrowserApi` for each extension before dispatch.
pub(crate) fn tab_events(
    window: u64,
    previous: &[TabInfo],
    current: &[TabInfo],
) -> Vec<BrowserEvent> {
    let mut events = Vec::new();
    let old_by_id: BTreeMap<u64, &TabInfo> = previous.iter().map(|tab| (tab.id, tab)).collect();
    let new_by_id: BTreeMap<u64, &TabInfo> = current.iter().map(|tab| (tab.id, tab)).collect();

    for tab in current {
        let mut changes = serde_json::Map::new();
        match old_by_id.get(&tab.id) {
            Some(previous) => {
                if previous.url != tab.url {
                    changes.insert("url".into(), serde_json::json!(tab.url));
                }
                if previous.title != tab.title {
                    changes.insert("title".into(), serde_json::json!(tab.title));
                }
                if previous.favicon_url != tab.favicon_url {
                    changes.insert("favIconUrl".into(), serde_json::json!(tab.favicon_url));
                }
                if previous.loading != tab.loading {
                    changes.insert(
                        "status".into(),
                        serde_json::json!(if tab.loading { "loading" } else { "complete" }),
                    );
                }
                if previous.pinned != tab.pinned {
                    changes.insert("pinned".into(), serde_json::json!(tab.pinned));
                }
                if previous.audible != tab.audible {
                    changes.insert("audible".into(), serde_json::json!(tab.audible));
                }
                if previous.muted != tab.muted {
                    changes.insert(
                        "mutedInfo".into(),
                        serde_json::json!({ "muted": tab.muted }),
                    );
                }
                if previous.discarded != tab.discarded {
                    changes.insert("discarded".into(), serde_json::json!(tab.discarded));
                }
            }
            None => {
                changes.insert(
                    "status".into(),
                    serde_json::json!(if tab.loading { "loading" } else { "complete" }),
                );
            }
        }
        if !changes.is_empty() {
            events.push(BrowserEvent::TabsUpdated {
                tab_id: tab.id,
                change_info: serde_json::Value::Object(changes),
                private: tab.private,
            });
        }
    }

    let windows: BTreeMap<u64, (Option<u64>, Option<u64>)> = {
        let mut active = BTreeMap::new();
        for tab in previous {
            let entry = active.entry(tab.window_id).or_insert((None, None));
            if tab.active {
                entry.0 = Some(tab.id);
            }
        }
        for tab in current {
            let entry = active.entry(tab.window_id).or_insert((None, None));
            if tab.active {
                entry.1 = Some(tab.id);
            }
        }
        active
    };
    for (window_id, (old_active, new_active)) in windows {
        if old_active != new_active
            && let Some(tab_id) = new_active
            && let Some(tab) = new_by_id.get(&tab_id)
        {
            events.push(BrowserEvent::TabsActivated {
                tab_id,
                window_id,
                private: tab.private,
            });
        }
    }

    for tab in previous {
        if !new_by_id.contains_key(&tab.id) {
            events.push(BrowserEvent::TabsRemoved {
                tab_id: tab.id,
                window_id: tab.window_id,
                is_window_closing: tab.window_id == window && current.is_empty(),
                private: tab.private,
            });
        }
    }
    events
}

/// A window closed.
pub(crate) fn retire(window: u64) -> RetiredWindow {
    let mut shared = shared();
    let snapshot = shared.windows.remove(&window);
    shared.actions.remove(&window);
    shared.reserved.retain(|_, owner| *owner != window);
    let focus_event = if shared.focused == Some(window) {
        if shared.windows.is_empty() {
            shared.focused = None;
            shared.pending_focus_loss = None;
            Some(BrowserEvent::WindowsFocusChanged {
                window_id: None,
                private: false,
            })
        } else {
            shared.pending_focus_loss = Some((window, Instant::now()));
            None
        }
    } else {
        None
    };
    RetiredWindow {
        snapshot,
        focus_event,
    }
}

/// The actions queued for `window`, oldest first.
pub(crate) fn take_actions(window: u64) -> Vec<Action> {
    shared()
        .actions
        .get_mut(&window)
        .map(|queue| queue.drain(..).collect())
        .unwrap_or_default()
}

/// Whether `id` was handed to an extension for a tab its window has yet to publish.
#[cfg(test)]
pub(crate) fn is_reserved(id: u64) -> bool {
    shared().reserved.contains_key(&id)
}

/// The browser as `chrome.tabs` and `chrome.windows` see it. Cheap to make; holds nothing.
#[cfg(any(feature = "ladybird-bridge", test))]
pub(crate) struct ProcessHost {
    /// Makes the ID of a tab an extension creates. Tab IDs are process-wide and never reused.
    pub(crate) next_tab_id: fn() -> u64,
}

#[cfg(any(feature = "ladybird-bridge", test))]
impl ProcessHost {
    fn owner(shared: &Shared, tab: u64) -> Option<u64> {
        shared
            .windows
            .iter()
            .find(|(_, window)| window.tabs.iter().any(|candidate| candidate.id == tab))
            .map(|(id, _)| *id)
            // A tab an extension created, whose window has not published it yet, is still its window's to act on.
            .or_else(|| shared.reserved.get(&tab).copied())
    }

    fn queue(shared: &mut Shared, window: u64, action: Action) {
        shared.actions.entry(window).or_default().push_back(action);
    }
}

#[cfg(any(feature = "ladybird-bridge", test))]
const GONE: &str = "No tab with that id.";

#[cfg(any(feature = "ladybird-bridge", test))]
impl BrowserHost for ProcessHost {
    fn tabs(&self) -> Vec<TabInfo> {
        let shared = shared();
        shared
            .windows
            .values()
            .flat_map(|window| window.tabs.iter().cloned())
            .collect()
    }

    fn windows(&self) -> Vec<WindowInfo> {
        let shared = shared();
        shared
            .windows
            .iter()
            .map(|(id, window)| WindowInfo {
                id: *id,
                focused: shared.focused == Some(*id),
                private: window.private,
                state: None,
                bounds: Default::default(),
            })
            .collect()
    }

    fn last_focused_window(&self) -> Option<u64> {
        let shared = shared();
        shared
            .last_focused
            .filter(|id| shared.windows.contains_key(id))
            .or_else(|| shared.windows.keys().next().copied())
    }

    fn create_tab(&mut self, spec: &TabCreate) -> Result<u64, String> {
        if spec.pinned {
            return Err("Creating a pinned tab is not supported yet.".into());
        }
        if spec.index.is_some() {
            return Err("Placing a tab at an index is not supported yet.".into());
        }
        let mut shared = shared();
        let window = match spec.window_id {
            Some(id) if shared.windows.contains_key(&id) => id,
            Some(_) => return Err("No window with that id.".into()),
            None => shared
                .focused
                .filter(|id| shared.windows.contains_key(id))
                .or_else(|| shared.windows.keys().next().copied())
                .ok_or("There is no window to open the tab in.")?,
        };
        let id = (self.next_tab_id)();
        shared.reserved.insert(id, window);
        Self::queue(
            &mut shared,
            window,
            Action::Create {
                id,
                url: spec.url.as_ref().map(ToString::to_string),
                active: spec.active,
            },
        );
        // Visible at once, so a `get` straight after `create` finds it.
        let index = u32::try_from(shared.windows[&window].tabs.len()).unwrap_or(u32::MAX);
        let private = shared.windows[&window].private;
        let url = spec
            .url
            .as_ref()
            .map_or_else(|| "about:blank".to_owned(), ToString::to_string);
        if let Some(snapshot) = shared.windows.get_mut(&window) {
            snapshot.tabs.push(TabInfo {
                id,
                window_id: window,
                index,
                active: false,
                pinned: false,
                highlighted: false,
                audible: false,
                muted: false,
                discarded: false,
                private,
                loading: true,
                url: String::new(),
                pending_url: Some(url),
                title: String::new(),
                favicon_url: None,
                opener_tab_id: spec.opener_tab_id,
            });
        }
        Ok(id)
    }

    fn update_tab(&mut self, tab: u64, update: &TabUpdate) -> Result<(), String> {
        if update.highlighted.is_some() {
            return Err("Highlighting tabs is not supported yet.".into());
        }
        if update.pinned.is_some() {
            return Err("Changing a tab's pinned state is not supported yet.".into());
        }
        let mut shared = shared();
        let window = Self::owner(&shared, tab).ok_or(GONE)?;
        if let Some(url) = &update.url {
            Self::queue(
                &mut shared,
                window,
                Action::Navigate {
                    tab,
                    url: url.to_string(),
                },
            );
        }
        if let Some(muted) = update.muted {
            Self::queue(&mut shared, window, Action::SetMuted { tab, muted });
        }
        if update.active == Some(true) {
            Self::queue(&mut shared, window, Action::Activate(tab));
        } else if update.active == Some(false) {
            return Err("A tab cannot be made inactive; activate another.".into());
        }
        Ok(())
    }

    fn remove_tab(&mut self, tab: u64) -> Result<(), String> {
        let mut shared = shared();
        let window = Self::owner(&shared, tab).ok_or(GONE)?;
        Self::queue(&mut shared, window, Action::Remove(tab));
        Ok(())
    }

    fn reload_tab(&mut self, tab: u64, bypass_cache: bool) -> Result<(), String> {
        let mut shared = shared();
        let window = Self::owner(&shared, tab).ok_or(GONE)?;
        Self::queue(&mut shared, window, Action::Reload { tab, bypass_cache });
        Ok(())
    }

    fn create_window(&mut self, _: &WindowCreate) -> Result<u64, String> {
        Err("Creating a window is not supported yet.".into())
    }

    fn update_window(&mut self, window: u64, _: &WindowUpdate) -> Result<(), String> {
        if !shared().windows.contains_key(&window) {
            return Err(format!("No window with id: {window}"));
        }
        Err("Changing a window is not supported yet.".into())
    }

    fn remove_window(&mut self, window: u64) -> Result<(), String> {
        if !shared().windows.contains_key(&window) {
            return Err(format!("No window with id: {window}"));
        }
        Err("Closing a window is not supported yet.".into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    // The state is process-wide, so state and action tests share one lock and use their own windows.

    fn next_id() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1000);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    fn tab(id: u64, window: u64, private: bool) -> TabInfo {
        TabInfo {
            id,
            window_id: window,
            index: 0,
            active: true,
            pinned: false,
            highlighted: true,
            audible: false,
            muted: false,
            discarded: false,
            private,
            loading: false,
            url: "https://a.test/".into(),
            pending_url: None,
            title: "A".into(),
            favicon_url: None,
            opener_tab_id: None,
        }
    }

    fn host() -> ProcessHost {
        ProcessHost {
            next_tab_id: next_id,
        }
    }

    #[test]
    fn a_window_publishes_and_the_host_reads_every_window() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        publish(
            901,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(1, 901, false)],
            },
        );
        publish(
            902,
            WindowSnapshot {
                private: true,
                tabs: vec![tab(2, 902, true)],
            },
        );
        let _ = focused_event(Some(902), false);
        let host = host();
        let ids: Vec<u64> = host
            .tabs()
            .iter()
            .map(|tab| tab.id)
            .filter(|id| *id < 10)
            .collect();
        assert_eq!(ids, [1, 2]);
        assert_eq!(host.last_focused_window(), Some(902));
        assert!(
            host.windows()
                .iter()
                .any(|window| window.id == 902 && window.focused && window.private)
        );
        let _ = retire(902);
        assert_eq!(
            host.last_focused_window(),
            Some(901),
            "the focused window went away"
        );
        let _ = retire(901);
    }

    #[test]
    fn focus_loss_reports_none_but_a_window_switch_cancels_it() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        let first = next_id();
        let second = next_id();
        publish(
            first,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(first + 100, first, false)],
            },
        );
        publish(
            second,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(second + 100, second, false)],
            },
        );
        let _ = focused_event(Some(first), false);
        window_blurred(first);
        let _ = focused_event(Some(second), false);
        std::thread::sleep(Duration::from_millis(130));
        assert!(
            poll_focus_loss().is_none(),
            "switching windows must cancel focus loss"
        );

        window_blurred(second);
        std::thread::sleep(Duration::from_millis(130));
        assert!(matches!(
            poll_focus_loss(),
            Some(BrowserEvent::WindowsFocusChanged {
                window_id: None,
                private: false
            })
        ));
        let _ = retire(first);
        let _ = retire(second);
    }

    #[test]
    fn a_created_tab_is_reserved_visible_and_queued_for_its_window() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        publish(
            911,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(11, 911, false)],
            },
        );
        let _ = focused_event(Some(911), false);
        let mut host = host();
        let spec = TabCreate {
            url: Some(url::Url::parse("https://n.test/").unwrap()),
            active: true,
            ..TabCreate::default()
        };
        let id = host.create_tab(&spec).unwrap();
        assert!(is_reserved(id));
        let created = host.tabs().into_iter().find(|tab| tab.id == id).unwrap();
        assert_eq!(created.window_id, 911);
        assert!(created.loading);
        assert_eq!(created.pending_url.as_deref(), Some("https://n.test/"));
        assert_eq!(
            take_actions(911),
            [Action::Create {
                id,
                url: Some("https://n.test/".into()),
                active: true
            }]
        );
        assert!(take_actions(911).is_empty(), "an action is taken once");
        // The window opens it and publishes it: the reservation is spent.
        publish(
            911,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(11, 911, false), tab(id, 911, false)],
            },
        );
        assert!(!is_reserved(id));
        let _ = retire(911);
    }

    #[test]
    fn an_explicit_unknown_window_is_not_replaced_with_the_focused_window() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        publish(
            912,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(12, 912, false)],
            },
        );
        let _ = focused_event(Some(912), false);
        let mut host = host();
        assert_eq!(
            host.create_tab(&TabCreate {
                window_id: Some(999),
                ..TabCreate::default()
            }),
            Err("No window with that id.".into())
        );
        assert!(take_actions(912).is_empty());
        retire(912);
    }

    #[test]
    fn actions_go_to_the_window_that_owns_the_tab_and_a_gone_tab_is_an_error() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        publish(
            921,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(21, 921, false)],
            },
        );
        publish(
            922,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(22, 922, false)],
            },
        );
        let mut host = host();
        host.reload_tab(22, true).unwrap();
        host.remove_tab(21).unwrap();
        host.update_tab(
            22,
            &TabUpdate {
                url: Some(url::Url::parse("https://x.test/").unwrap()),
                muted: Some(true),
                active: Some(true),
                ..TabUpdate::default()
            },
        )
        .unwrap();
        assert_eq!(take_actions(921), [Action::Remove(21)]);
        assert_eq!(
            take_actions(922),
            [
                Action::Reload {
                    tab: 22,
                    bypass_cache: true
                },
                Action::Navigate {
                    tab: 22,
                    url: "https://x.test/".into()
                },
                Action::SetMuted {
                    tab: 22,
                    muted: true
                },
                Action::Activate(22),
            ]
        );
        assert!(host.remove_tab(9999).is_err());
        let _ = retire(921);
        let _ = retire(922);
    }

    #[test]
    fn what_is_not_supported_is_refused_by_name_and_does_nothing() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        publish(
            931,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(31, 931, false)],
            },
        );
        let mut host = host();
        assert!(
            host.create_tab(&TabCreate {
                pinned: true,
                ..TabCreate::default()
            })
            .is_err()
        );
        assert!(
            host.update_tab(
                31,
                &TabUpdate {
                    pinned: Some(true),
                    ..TabUpdate::default()
                }
            )
            .is_err()
        );
        assert!(
            host.update_tab(
                31,
                &TabUpdate {
                    highlighted: Some(true),
                    ..TabUpdate::default()
                }
            )
            .is_err()
        );
        assert!(host.create_window(&WindowCreate::default()).is_err());
        assert!(host.update_window(931, &WindowUpdate::default()).is_err());
        assert!(host.remove_window(931).is_err());
        assert!(take_actions(931).is_empty());
        let _ = retire(931);
    }

    #[test]
    fn retiring_a_window_returns_its_tabs_for_removed_events() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        let window = next_id();
        let first = tab(next_id(), window, false);
        let second = tab(next_id(), window, true);
        publish(
            window,
            WindowSnapshot {
                private: false,
                tabs: vec![first.clone(), second.clone()],
            },
        );

        let retired = retire(window)
            .snapshot
            .expect("published window is retired");

        assert_eq!(retired.tabs, [first, second]);
        assert!(
            retire(window).snapshot.is_none(),
            "retirement is delivered once"
        );
    }

    #[test]
    fn closing_the_last_focused_window_reports_window_id_none() {
        let _turn = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        let window = next_id();
        publish(
            window,
            WindowSnapshot {
                private: false,
                tabs: vec![tab(next_id(), window, false)],
            },
        );
        let _ = focused_event(Some(window), false);

        let retired = retire(window);

        assert_eq!(
            retired.focus_event,
            Some(BrowserEvent::WindowsFocusChanged {
                window_id: None,
                private: false
            })
        );
    }
}
