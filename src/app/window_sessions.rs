// SPDX-License-Identifier: GPL-3.0-only

//! Each window's saved session, kept in one process-wide registry and written to storage as a
//! whole.

use crate::storage::{Session, Storage};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

pub(super) static SESSION_REGISTRY: OnceLock<Mutex<BTreeMap<u64, Session>>> = OnceLock::new();

/// The final window that was closed on purpose. Its snapshot stays in the registry, and restores
/// on the next launch, until a later window saves tabs of its own.
static LAST_CLOSED_WINDOW: Mutex<Option<u64>> = Mutex::new(None);

fn last_closed_window() -> std::sync::MutexGuard<'static, Option<u64>> {
    LAST_CLOSED_WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn send_session_registry_snapshot(registry: &BTreeMap<u64, Session>, storage: &Storage) {
    let sessions = registry.values().cloned().collect();
    if let Err(error) = storage.save_sessions_for_launch(sessions, true) {
        eprintln!("Elaris: {error}");
    }
}

pub(crate) fn store_window_session(id: u64, session: Session, storage: &Storage) {
    store_window_session_in(
        SESSION_REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new())),
        id,
        session,
        storage,
    );
}

fn store_window_session_in(
    registry: &Mutex<BTreeMap<u64, Session>>,
    id: u64,
    session: Session,
    storage: &Storage,
) {
    let mut registry = registry.lock().expect("session registry poisoned");
    let mut last_closed = last_closed_window();
    let closed = last_closed.filter(|closed| *closed != id);
    if !session.has_restorable_tabs() {
        // A blank window never evicts the closed window, and is not written beside it, so the
        // next launch does not open an empty window next to the restored one.
        if closed.is_some() {
            registry.remove(&id);
        } else {
            registry.insert(id, session);
        }
    } else {
        if let Some(closed) = closed {
            registry.remove(&closed);
            *last_closed = None;
        }
        registry.insert(id, session);
    }
    drop(last_closed);
    send_session_registry_snapshot(&registry, storage);
}

#[cfg(test)]
pub(super) fn reset_last_closed() {
    *last_closed_window() = None;
}

/// The closed final window a snapshot with tabs from window `id` would replace, if any.
pub(super) fn last_closed_other_than(id: u64) -> Option<u64> {
    last_closed_window().filter(|closed| *closed != id)
}

/// Forgets `closed` as the last closed window once its registry entry has been dropped.
pub(super) fn clear_last_closed(closed: u64) {
    let mut last_closed = last_closed_window();
    if *last_closed == Some(closed) {
        *last_closed = None;
    }
}

pub(super) fn seed_window_session(id: u64, session: Session) {
    SESSION_REGISTRY
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("session registry poisoned")
        .insert(id, session);
}

pub(crate) fn remove_window_session(id: u64, storage: &Storage) {
    remove_window_session_from(
        SESSION_REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new())),
        id,
        storage,
    );
}

fn remove_window_session_from(
    registry: &Mutex<BTreeMap<u64, Session>>,
    id: u64,
    storage: &Storage,
) {
    let mut registry = registry.lock().expect("session registry poisoned");
    registry.remove(&id);
    send_session_registry_snapshot(&registry, storage);
}

/// Writes the session after the final window `id` closes. A window with restorable tabs stays in
/// the collection and restores on the next launch, on every platform, replacing the previous
/// closed window. A blank (or private, so unregistered) final window leaves that one in place.
pub(crate) fn save_closed_final_session(id: u64, storage: &Storage) {
    let mut registry = SESSION_REGISTRY
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("session registry poisoned");
    let has_tabs = registry.get(&id).is_some_and(Session::has_restorable_tabs);
    if has_tabs {
        if let Some(previous) = last_closed_other_than(id) {
            registry.remove(&previous);
        }
        *last_closed_window() = Some(id);
    } else {
        registry.remove(&id);
    }
    send_session_registry_snapshot(&registry, storage);
}
