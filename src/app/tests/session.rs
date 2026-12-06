// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::omnibox;
use crate::storage::{Paths, SessionTab, Storage};
use elaris_ui::Mods;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_STORAGE_STRESS: AtomicU64 = AtomicU64::new(1);

#[test]
fn restored_sessions_keep_internal_pages_in_their_tab_positions() {
    let mut state = AppState::new(None);
    let session = Session::new(
        vec![
            SessionTab {
                url: "https://one.example/".into(),
                title: "One".into(),
                favicon: None,
            },
            SessionTab {
                url: "elaris://settings".into(),
                title: "Settings".into(),
                favicon: None,
            },
            SessionTab {
                url: "https://three.example/".into(),
                title: "Three".into(),
                favicon: None,
            },
        ],
        1,
    );
    state.restore_session(&session);
    assert_eq!(state.browser.tabs().len(), 3);
    assert_eq!(state.browser.active_tab().unwrap().url, "elaris://settings");
    assert!(state.browser.active_tab().unwrap().is_internal());
    assert!(state.browser.tabs()[0].engine.deferred_load);
    assert!(state.browser.tabs()[2].engine.deferred_load);
}

#[test]
fn concurrent_window_churn_keeps_the_final_session_snapshot_complete() {
    const WINDOWS: usize = 6;
    const UPDATES_PER_WINDOW: usize = 64;

    let id = NEXT_STORAGE_STRESS.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "elaris-window-session-stress-{}-{id}",
        std::process::id()
    ));
    let paths = Paths {
        application_dir: root.clone(),
        profile_dir: root.join("profile"),
        history_file: root.join("history.sqlite"),
        session_file: root.join("session.json"),
        download_history_file: root.join("downloads.json"),
        bookmarks_file: root.join("bookmarks.toml"),
        passport_file: root.join("passport.json"),
        config_file: root.join("config.toml"),
    };
    let storage = Arc::new(Storage::open(paths.clone()).expect("open isolated storage"));
    let registry = Arc::new(Mutex::new(BTreeMap::new()));

    let workers: Vec<_> = (0..WINDOWS)
        .map(|window| {
            let storage = Arc::clone(&storage);
            let registry = Arc::clone(&registry);
            std::thread::spawn(move || {
                let window_id = 20_000 + window as u64;
                let destination_id = 20_000 + ((window + 1) % WINDOWS) as u64;
                for update in 0..UPDATES_PER_WINDOW {
                    let mut sessions = registry.lock().expect("session registry poisoned");
                    let mut source = sessions
                        .remove(&window_id)
                        .unwrap_or_else(|| Session::new(Vec::new(), 0));
                    source.tabs.push(SessionTab {
                        url: format!("https://window-{window}-update-{update}.example/"),
                        title: format!("Window {window} update {update}"),
                        favicon: None,
                    });
                    let destination = sessions
                        .entry(destination_id)
                        .or_insert_with(|| Session::new(Vec::new(), 0));
                    destination.tabs.push(source.tabs.remove(0));
                    if update % 11 == 0 {
                        destination.tabs.append(&mut source.tabs);
                    } else {
                        sessions.insert(window_id, source);
                    }
                    super::super::send_session_registry_snapshot(&sessions, &storage);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("window persistence worker completes");
    }

    let expected: Vec<_> = {
        let current = registry.lock().expect("session registry poisoned");
        super::super::send_session_registry_snapshot(&current, &storage);
        current.values().cloned().collect()
    };
    storage
        .commit_merged_session(expected.clone())
        .expect("acknowledge final multi-window snapshot");
    storage
        .flush_on_close()
        .expect("drain all window snapshots");

    let restore_storage = Storage::open(paths.clone()).expect("reopen window snapshot");
    let restored = restore_storage
        .take_sessions()
        .expect("restore window snapshot");
    assert_eq!(restored, expected);
    let urls: Vec<_> = restored
        .iter()
        .flat_map(|session| session.tabs.iter().map(|tab| tab.url.as_str()))
        .collect();
    assert_eq!(urls.len(), WINDOWS * UPDATES_PER_WINDOW);
    assert_eq!(
        urls.iter().copied().collect::<HashSet<_>>().len(),
        urls.len()
    );

    let metrics = storage.queue_metrics();
    assert_eq!(metrics.queued, 0);
    assert!(metrics.peak_queued > 0);
    assert!(metrics.session_writes > 0);
    assert!(!metrics.worst_session_latency.is_zero());
    println!(
        "headless window churn: peak_queue={} session_writes={} worst_save_ms={:.2}",
        metrics.peak_queued,
        metrics.session_writes,
        metrics.worst_session_latency.as_secs_f64() * 1000.0,
    );

    drop(storage);
    drop(restore_storage);
    std::fs::remove_dir_all(root).expect("remove isolated stress profile");
}

#[test]
fn quitting_with_a_window_open_restores_its_tabs() {
    let _registry = super::session_registry_guard();
    fn storage_paths(label: &str) -> (std::path::PathBuf, Paths) {
        let id = NEXT_STORAGE_STRESS.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "elaris-session-lifecycle-{label}-{}-{id}",
            std::process::id()
        ));
        let paths = Paths {
            application_dir: root.clone(),
            profile_dir: root.join("profile"),
            history_file: root.join("history.sqlite"),
            session_file: root.join("session.json"),
            download_history_file: root.join("downloads.json"),
            bookmarks_file: root.join("bookmarks.toml"),
            passport_file: root.join("passport.json"),
            config_file: root.join("config.toml"),
        };
        (root, paths)
    }

    fn state_with_tabs(storage: &Arc<Storage>) -> (AppState, Session) {
        let mut state = AppState::new(Some("https://first.example/"));
        state.storage = Some(Arc::clone(storage));
        let first = state.browser.active_tab().expect("first tab exists").id();
        state
            .browser
            .open_tab("https://second.example/")
            .expect("open second tab");
        state
            .browser
            .open_tab("https://third.example/")
            .expect("open third tab");
        state.activate(first);
        let expected = state.session_snapshot();
        (state, expected)
    }

    let (normal_root, normal_paths) = storage_paths("quit");
    let normal_storage = Arc::new(Storage::open(normal_paths.clone()).expect("open storage"));
    let (mut normal_state, expected) = state_with_tabs(&normal_storage);
    crate::app::shut_down(&mut normal_state, &mut Tx::default());
    forget_registered(normal_state.window_id);
    drop(normal_state);
    drop(normal_storage);

    let restored_storage = Storage::open(normal_paths).expect("reopen storage after quit");
    assert_eq!(restored_storage.take_sessions(), Some(vec![expected]));
    drop(restored_storage);
    std::fs::remove_dir_all(normal_root).expect("remove normal quit profile");
}

fn closed_window_storage(label: &str) -> (std::path::PathBuf, Paths, Arc<Storage>) {
    let id = NEXT_STORAGE_STRESS.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "elaris-closed-poll-{label}-{}-{id}",
        std::process::id()
    ));
    let paths = Paths {
        application_dir: root.clone(),
        profile_dir: root.join("profile"),
        history_file: root.join("history.sqlite"),
        session_file: root.join("session.json"),
        download_history_file: root.join("downloads.json"),
        bookmarks_file: root.join("bookmarks.toml"),
        passport_file: root.join("passport.json"),
        config_file: root.join("config.toml"),
    };
    let storage = Arc::new(Storage::open(paths.clone()).expect("open storage"));
    (root, paths, storage)
}

fn window_with_tabs(storage: &Arc<Storage>, prefix: &str) -> AppState {
    let mut state = AppState::new(Some(&format!("https://{prefix}-a.example/")));
    state.storage = Some(Arc::clone(storage));
    state
        .browser
        .open_tab(&format!("https://{prefix}-b.example/"))
        .expect("open second tab");
    state.persist_session_if_changed();
    state
}

/// Drops a window's registry entry without writing, so one test's windows never reach the next.
fn forget_registered(id: u64) {
    if let Some(registry) = SESSION_REGISTRY.get() {
        registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }
}

fn restored_urls(paths: &Paths) -> (bool, Vec<String>) {
    let raw = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let file: serde_json::Value = serde_json::from_str(&raw).expect("parse session file");
    let urls = file["windows"]
        .as_array()
        .expect("windows array")
        .iter()
        .flat_map(|window| window["tabs"].as_array().expect("tabs array"))
        .map(|tab| tab["url"].as_str().expect("tab url").to_owned())
        .collect();
    (file["restore_on_launch"] == true, urls)
}

fn registry_has(id: u64) -> bool {
    registered_session_is_empty(id).is_some()
}

fn registered_session_is_empty(id: u64) -> Option<bool> {
    let registry = SESSION_REGISTRY.get()?.lock().ok()?;
    registry.get(&id).map(|session| session.tabs.is_empty())
}

fn assert_no_zero_tab_window(file: &serde_json::Value, raw: &str) {
    let windows = file["windows"].as_array().expect("windows array");
    assert!(
        windows
            .iter()
            .all(|w| !w["tabs"].as_array().expect("tabs array").is_empty()),
        "{raw}"
    );
}

/// Registers `id` as an open window, the way `queue_browser_window` does for a real one.
fn register_test_window(id: u64) {
    let app = elaris_ui::App::new(crate::app_spec(AppState::new_window, false))
        .init(AppState::new_window);
    let window = elaris_ui::open_window(elaris_ui::WindowSpec::from_app(
        format!("session-test-{id}"),
        app,
    ));
    crate::app::register_window(id, window);
}

#[test]
fn polling_a_closed_final_window_does_not_overwrite_the_closed_session() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("final");
    let mut state = window_with_tabs(&storage, "final-poll");
    crate::app::window_closed(&mut state, &mut Tx::default());
    // A hidden macOS host keeps polling after close, so the poll path runs on a closed window.
    state.persist_session_if_changed();
    storage.flush_on_close().expect("flush session writes");

    assert_ne!(registered_session_is_empty(state.window_id), Some(true));
    let raw = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let file: serde_json::Value = serde_json::from_str(&raw).expect("parse session file");
    // The closed window's real tabs restore; it is never saved as an empty window.
    assert_eq!(file["restore_on_launch"], true, "{raw}");
    assert_no_zero_tab_window(&file, &raw);
    assert!(raw.contains("final-poll-a.example"), "{raw}");
    assert!(raw.contains("final-poll-b.example"), "{raw}");

    forget_registered(state.window_id);
    drop(state);
    drop(storage);
    std::fs::remove_dir_all(root).expect("remove closed poll profile");
}

#[test]
fn closing_the_final_window_then_quitting_restores_it() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("restore-a");
    let mut a = window_with_tabs(&storage, "restore-a");
    // Linux runs on_close before quitting() is true, then the app shuts down.
    crate::app::window_closed(&mut a, &mut Tx::default());
    storage.flush_on_close().expect("flush after close");
    assert!(restored_urls(&paths).0, "the close write already restores");
    crate::app::shut_down(&mut a, &mut Tx::default());
    storage.flush_on_close().expect("flush session writes");
    drop(storage);

    let reopened = Storage::open(paths.clone()).expect("reopen storage");
    let sessions = reopened.take_sessions().expect("restore_on_launch is true");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].tabs.len(), 2);
    drop(reopened);
    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert!(urls.contains(&"https://restore-a-a.example/".to_owned()));
    assert!(urls.contains(&"https://restore-a-b.example/".to_owned()));

    forget_registered(a.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn a_later_window_with_tabs_replaces_the_last_closed_window() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("replace");
    let mut a = window_with_tabs(&storage, "replace-a");
    crate::app::window_closed(&mut a, &mut Tx::default());
    assert!(registry_has(a.window_id));
    let mut b = window_with_tabs(&storage, "replace-b");
    assert!(!registry_has(a.window_id), "B's tabs evict the closed A");

    crate::app::shut_down(&mut b, &mut Tx::default());
    drop(storage);
    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert!(urls.iter().any(|url| url.contains("replace-b")), "{urls:?}");
    assert!(
        !urls.iter().any(|url| url.contains("replace-a")),
        "{urls:?}"
    );

    forget_registered(b.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn a_later_window_without_tabs_does_not_evict_the_last_closed_window() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("keep");
    let mut a = window_with_tabs(&storage, "keep-a");
    crate::app::window_closed(&mut a, &mut Tx::default());
    storage.flush_on_close().expect("flush after close");
    assert!(restored_urls(&paths).0, "closing A leaves restore on");
    let mut b = AppState::new(None);
    b.storage = Some(Arc::clone(&storage));
    assert!(b.browser.tabs().is_empty());
    b.persist_session();
    assert!(registry_has(a.window_id), "a tabless window keeps A");
    crate::app::shut_down(&mut b, &mut Tx::default());
    drop(storage);

    let raw = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let file: serde_json::Value = serde_json::from_str(&raw).expect("parse session file");
    assert_eq!(file["restore_on_launch"], true, "{raw}");
    assert_no_zero_tab_window(&file, &raw);
    assert!(raw.contains("keep-a-a.example"), "{raw}");

    forget_registered(a.window_id);
    forget_registered(b.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn a_transfer_save_with_tabs_evicts_the_last_closed_window() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("transfer");
    let mut a = window_with_tabs(&storage, "transfer-a");
    crate::app::window_closed(&mut a, &mut Tx::default());
    assert!(registry_has(a.window_id));

    // B's first save with tabs arrives through a transfer, not store_window_session.
    let mut b = AppState::new(Some("https://transfer-b.example/"));
    b.storage = Some(Arc::clone(&storage));
    b.persist_transfer(u64::MAX, &Session::new(Vec::new(), 0))
        .expect("persist transfer");
    assert!(
        !registry_has(a.window_id),
        "the transfer evicts the closed A"
    );
    storage.flush_on_close().expect("flush");
    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert!(
        !urls.iter().any(|url| url.contains("transfer-a")),
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|url| url.contains("transfer-b")),
        "{urls:?}"
    );

    forget_registered(b.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn a_blank_final_window_leaves_the_closed_window_tracked() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("blank-final");
    let mut a = window_with_tabs(&storage, "blank-a");
    crate::app::window_closed(&mut a, &mut Tx::default());
    // The Dock opens a tabless B, which stores a blank snapshot and is closed as the final window.
    let mut b = AppState::new(None);
    b.storage = Some(Arc::clone(&storage));
    assert!(b.browser.tabs().is_empty());
    b.persist_session();
    crate::app::window_closed(&mut b, &mut Tx::default());
    assert!(registry_has(a.window_id), "closing a blank B keeps A");
    assert!(!registry_has(b.window_id), "the blank B is not kept");
    storage.flush_on_close().expect("flush session writes");
    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert_eq!(
        urls,
        ["https://blank-a-a.example/", "https://blank-a-b.example/"],
        "after the blank B closes, the file holds only A"
    );

    let mut c = window_with_tabs(&storage, "blank-c");
    crate::app::shut_down(&mut c, &mut Tx::default());
    drop(storage);
    let raw = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let file: serde_json::Value = serde_json::from_str(&raw).expect("parse session file");
    assert_eq!(file["restore_on_launch"], true, "{raw}");
    assert_no_zero_tab_window(&file, &raw);
    assert!(raw.contains("blank-c-a.example"), "{raw}");
    assert!(!raw.contains("blank-a"), "A was replaced by C: {raw}");

    forget_registered(c.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn an_automatic_blank_tab_does_not_evict_the_last_closed_window() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("auto-blank");
    let mut a = window_with_tabs(&storage, "auto-blank-a");
    crate::app::window_closed(&mut a, &mut Tx::default());
    // Horizontal tabs with open_tab_on_startup give every new window an about:blank tab.
    let mut b = AppState::new(None);
    b.storage = Some(Arc::clone(&storage));
    let blank = Session::new(
        vec![SessionTab {
            url: "about:blank".to_owned(),
            title: String::new(),
            favicon: None,
        }],
        0,
    );
    assert!(!blank.has_restorable_tabs());
    let empty = Session::new(
        vec![SessionTab {
            url: String::new(),
            title: String::new(),
            favicon: None,
        }],
        0,
    );
    assert!(!empty.has_restorable_tabs());
    crate::app::store_window_session(b.window_id, blank.clone(), &storage);
    assert!(registry_has(a.window_id), "a blank tab keeps A");
    b.persist_transfer(u64::MAX, &blank)
        .expect("persist transfer");
    assert!(registry_has(a.window_id), "a blank transfer keeps A");
    crate::app::shut_down(&mut b, &mut Tx::default());
    drop(storage);

    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert!(
        urls.iter().any(|url| url.contains("auto-blank-a-a")),
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|url| url.contains("auto-blank-a-b")),
        "{urls:?}"
    );

    forget_registered(a.window_id);
    // The transfer registered its blank source snapshot under this id.
    forget_registered(u64::MAX);
    forget_registered(b.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn a_final_window_holding_only_a_blank_tab_is_not_kept() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("blank-tab-final");
    let b = AppState::new(None);
    let blank = Session::new(
        vec![SessionTab {
            url: "about:blank".to_owned(),
            title: String::new(),
            favicon: None,
        }],
        0,
    );
    crate::app::store_window_session(b.window_id, blank, &storage);
    assert!(
        registry_has(b.window_id),
        "with no closed window, a blank window is saved"
    );
    crate::app::save_closed_final_session(b.window_id, &storage);
    assert!(
        !registry_has(b.window_id),
        "a final window holding only a blank tab is not kept as the last closed window"
    );
    storage.flush_on_close().expect("flush session writes");
    drop(storage);

    let (_, urls) = restored_urls(&paths);
    assert!(urls.is_empty(), "{urls:?}");

    forget_registered(b.window_id);
    std::fs::remove_dir_all(root).expect("remove profile");
}

#[test]
fn polling_a_closed_window_keeps_it_out_of_a_multi_window_session() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("multi");
    let mut kept = window_with_tabs(&storage, "kept-poll");
    let mut closed = window_with_tabs(&storage, "closed-poll");
    register_test_window(kept.window_id);
    register_test_window(closed.window_id);
    crate::app::window_closed(&mut closed, &mut Tx::default());
    assert_eq!(
        registered_session_is_empty(closed.window_id),
        None,
        "closing one of several windows removes its session"
    );
    closed.persist_session_if_changed();
    kept.persist_session();
    storage.flush_on_close().expect("flush session writes");

    assert_eq!(registered_session_is_empty(closed.window_id), None);
    let raw = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let file: serde_json::Value = serde_json::from_str(&raw).expect("parse session file");
    let urls: Vec<&str> = file["windows"]
        .as_array()
        .expect("windows array")
        .iter()
        .flat_map(|window| window["tabs"].as_array().expect("tabs array"))
        .map(|tab| tab["url"].as_str().expect("tab url"))
        .collect();
    assert!(urls.contains(&"https://kept-poll-a.example/"), "{raw}");
    assert!(urls.contains(&"https://kept-poll-b.example/"), "{raw}");
    assert!(!urls.iter().any(|url| url.contains("closed-poll")), "{raw}");
    assert_eq!(file["restore_on_launch"], true, "{raw}");
    assert_no_zero_tab_window(&file, &raw);

    crate::app::unregister_window(kept.window_id);
    crate::app::remove_window_session(kept.window_id, &storage);
    drop(kept);
    drop(closed);
    drop(storage);
    std::fs::remove_dir_all(root).expect("remove closed poll profile");
}

#[test]
fn split_session_restores_placement_ratio_and_focused_tab() {
    let mut state = AppState::new(Some("one.example"));
    let first = state.browser.active_tab().unwrap().id();
    let second = state.browser.open_tab("two.example").unwrap();
    let third = state.browser.open_tab("three.example").unwrap();
    state
        .browser
        .move_tab_to(third, TabSection::Favourite, 0)
        .unwrap();
    state.browser.place_split(second, 0);
    state.browser.set_viewport([1008.0, 600.0]);
    state.browser.resize_split(625.0);
    state.activate(first);

    let json = serde_json::to_string(&state.session_snapshot()).unwrap();
    let session: Session = serde_json::from_str(&json).unwrap();
    let mut restored = AppState::new(None);
    restored.restore_session(&session);
    let split = restored.browser.split.unwrap();
    let left = restored.browser.tab(split.panes[0].unwrap()).unwrap();
    let right = restored.browser.tab(split.panes[1].unwrap()).unwrap();
    assert_eq!(left.url, "https://two.example");
    assert_eq!(right.url, "https://one.example");
    assert_eq!(split.ratio, 0.625);
    assert_eq!(restored.browser.focused_side(), 1);
    assert_eq!(restored.session_snapshot(), session);
}

#[test]
fn split_session_keeps_its_group_when_a_nonmember_tab_is_active() {
    let mut state = AppState::new(Some("one.example"));
    let left = state.browser.active_tab().unwrap().id();
    let right = state.browser.open_tab("two.example").unwrap();
    let other = state.browser.open_tab("three.example").unwrap();
    state.browser.place_split(left, 0);
    state.browser.place_split(right, 1);
    state.activate(other);

    let session = state.session_snapshot();
    let mut restored = AppState::new(None);
    restored.restore_session(&session);

    let restored_other = restored.browser.active_tab().unwrap().id();
    assert_ne!(restored_other, other);
    assert_eq!(
        restored.browser.tab(restored_other).unwrap().url,
        "https://three.example"
    );
    let split = restored.browser.split.unwrap();
    let left = split.panes[0].unwrap();
    let right = split.panes[1].unwrap();
    assert_eq!(
        restored.browser.tab(left).unwrap().url,
        "https://one.example"
    );
    assert_eq!(
        restored.browser.tab(right).unwrap().url,
        "https://two.example"
    );
    restored.activate(right);
    assert_eq!(restored.browser.visible_tabs(), [Some(left), Some(right)]);
}

#[test]
fn split_picker_can_cancel_and_select_an_existing_tab_by_keyboard() {
    use elaris_ui::{Env, Runtime};

    let mut state = AppState::new(Some("one.example"));
    let first = state.browser.active_tab().unwrap().id();
    let second = state.browser.open_tab("two.example").unwrap();
    let third = state.browser.open_tab("three.example").unwrap();
    state
        .browser
        .move_tab_to(third, TabSection::Favourite, 0)
        .unwrap();
    let mut runtime = Runtime::new(
        state,
        crate::ui::view,
        (1000.0, 640.0),
        Env::new(false, 1.0),
    );
    let open = |state: &mut AppState, tx: &mut Tx| {
        state.begin_split_picker(first, 1);
        tx.focus(crate::ui::viewport::PICKER, false);
    };
    let key = |runtime: &mut Runtime<AppState>, key| {
        runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
    };

    runtime.frame(0.0);
    runtime.update(open);
    runtime.frame(1.0 / 60.0);
    key(&mut runtime, Key::Escape);
    runtime.frame(2.0 / 60.0);
    assert!(runtime.state.browser.split.is_none());
    assert_eq!(runtime.state.browser.tabs().len(), 3);

    runtime.update(open);
    runtime.frame(3.0 / 60.0);
    runtime.frame(4.0 / 60.0);
    key(&mut runtime, Key::Down);
    runtime.frame(5.0 / 60.0);
    key(&mut runtime, Key::Enter);
    runtime.frame(6.0 / 60.0);
    assert_eq!(
        runtime.state.browser.visible_tabs(),
        [Some(second), Some(first)]
    );
    assert_eq!(runtime.state.browser.focused_side(), 0);
    assert_eq!(runtime.state.browser.tabs().len(), 3);
}
#[test]
fn dragging_the_current_tab_splits_it_with_the_last_used_tab_and_escape_cancels_a_preview() {
    use elaris_ui::{Env, Runtime};

    let mut state = AppState::new(Some("one.example"));
    let tab = state.browser.active_tab().unwrap().id();
    let other = state.browser.open_tab("two.example").unwrap();
    let mut runtime = Runtime::new(
        state,
        crate::ui::view,
        (1040.0, 640.0),
        Env::new(false, 1.0),
    );
    runtime.on_key = Some(crate::shortcuts::on_key);
    runtime.frame(0.0);
    let tab_key = format!("tab-{}", tab.raw());
    let [sx, sy, _, sh] = runtime
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(&tab_key))
        .unwrap()
        .rect;
    let start = [sx + 24.0, sy + sh / 2.0];
    let [x, y, w, h] = runtime
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(VIEWPORT))
        .unwrap()
        .rect;
    let target = [x + w * 0.75, y + h / 2.0];

    runtime.pointer_move(start[0], start[1]);
    runtime.pointer_down(start[0], start[1]);
    runtime.frame(0.0);
    runtime.pointer_move(target[0], target[1]);
    runtime.frame(1.0 / 60.0);
    assert_eq!(runtime.state.split_preview, Some(1));
    runtime.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    runtime.pointer_up(target[0], target[1]);
    runtime.frame(2.0 / 60.0);
    assert_eq!(runtime.state.split_preview, None);
    assert!(runtime.state.browser.split.is_none());

    for dt in [0.006, 0.013, 0.019, 0.008].into_iter().cycle().take(100) {
        runtime.frame(dt);
    }
    assert!(runtime.state.tab_drag.visual().is_none());
    let [sx, sy, _, sh] = runtime.presented(&tab_key).unwrap().0;
    let start = [sx + 24.0, sy + sh / 2.0];
    runtime.pointer_move(start[0], start[1]);
    runtime.pointer_down(start[0], start[1]);
    runtime.frame(1.0);
    runtime.pointer_move(target[0], target[1]);
    runtime.frame(1.0 + 1.0 / 60.0);
    runtime.pointer_up(target[0], target[1]);
    runtime.frame(1.0 + 2.0 / 60.0);
    assert_eq!(
        runtime.state.browser.visible_tabs(),
        [Some(other), Some(tab)]
    );
    assert!(!runtime.state.has_split_picker());
    assert_eq!(runtime.state.browser.tabs().len(), 2);
}
#[test]
fn sidebar_drag_retargets_the_preview_and_commits_without_reordering() {
    use elaris_ui::{Env, Runtime};

    let mut state = AppState::new(Some("one.example"));
    let first = state.browser.active_tab().unwrap().id();
    let second = state.browser.open_tab("two.example").unwrap();
    let mut runtime = Runtime::new(
        state,
        crate::ui::view,
        (1040.0, 640.0),
        Env::new(false, 1.0),
    );
    runtime.on_key = Some(crate::shortcuts::on_key);
    runtime.frame(0.0);
    let node = |runtime: &Runtime<AppState>, key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap()
    };
    let [x, y, _, h] = node(&runtime, &format!("tab-{}", second.raw())).rect;
    let start = [x + 24.0, y + h / 2.0];
    let [x, y, w, h] = node(&runtime, VIEWPORT).rect;
    let left = [x + w * 0.25, y + h / 2.0];
    let right = [x + w * 0.75, y + h / 2.0];

    runtime.pointer_move(start[0], start[1]);
    runtime.pointer_down(start[0], start[1]);
    runtime.frame(0.0);
    runtime.pointer_move(left[0], left[1]);
    runtime.frame(1.0 / 60.0);
    assert_eq!(runtime.state.split_preview, Some(0));
    assert!(runtime.state.browser.split.is_none());
    let source = node(&runtime, &format!("web-pane-{}", first.raw()));
    assert!(
        source.target[2] < source.rect[2] && source.rect[2] < w,
        "{:?} -> {:?}",
        source.rect,
        source.target
    );

    runtime.pointer_move(right[0], right[1]);
    runtime.frame(2.0 / 60.0);
    assert_eq!(runtime.state.split_preview, Some(1));
    runtime.pointer_up(right[0], right[1]);
    runtime.frame(3.0 / 60.0);
    assert_eq!(
        runtime.state.browser.visible_tabs(),
        [Some(first), Some(second)]
    );
    assert_eq!(runtime.state.browser.focused_side(), 1);
    assert_eq!(runtime.state.split_preview, None);
    assert_eq!(runtime.state.browser.tabs()[1].id(), second);

    runtime.set_system_reduced_motion(true);
    let [divider_x, divider_y, _, _] = node(&runtime, "split-divider").target;
    let pointer = [divider_x + 4.0, divider_y + 50.0];
    let distance = node(&runtime, VIEWPORT).target[2] - 300.0;
    runtime.frame(4.0 / 60.0);
    runtime.pointer_down(pointer[0], pointer[1]);
    runtime.pointer_move(pointer[0] - distance, pointer[1]);
    runtime.frame(5.0 / 60.0);
    runtime.pointer_up(pointer[0] - distance, pointer[1]);
    runtime.frame(6.0 / 60.0);
    assert!((node(&runtime, VIEWPORT).rect[2] - 300.0).abs() < 1.0);
    let [right_x, right_y, _, _] = node(&runtime, "right-page-viewport").rect;
    runtime.pointer_down(right_x + 10.0, right_y + 10.0);
    runtime.pointer_up(right_x + 10.0, right_y + 10.0);
    runtime.frame(7.0 / 60.0);
    assert_eq!(runtime.state.browser.focused_side(), 1);
    let [left_x, left_y, _, _] = node(&runtime, VIEWPORT).rect;
    runtime.pointer_down(left_x + 10.0, left_y + 10.0);
    runtime.pointer_up(left_x + 10.0, left_y + 10.0);
    runtime.frame(8.0 / 60.0);
    assert_eq!(runtime.state.browser.focused_side(), 0);
}
#[test]
fn session_restoration_keeps_tab_order_and_active_tab() {
    let mut state = AppState::new(None);
    let session = Session::new(
        vec![
            SessionTab {
                url: "https://one.example/".into(),
                title: "One".into(),
                favicon: None,
            },
            SessionTab {
                url: "https://two.example/".into(),
                title: "Two".into(),
                favicon: None,
            },
            SessionTab {
                url: "https://three.example/".into(),
                title: "Three".into(),
                favicon: None,
            },
        ],
        1,
    );

    state.restore_session(&session);

    let tabs = state.browser.tabs();
    assert_eq!(tabs.len(), 3);
    assert_eq!(tabs[0].url, "https://one.example/");
    assert_eq!(tabs[1].url, "https://two.example/");
    assert_eq!(tabs[2].url, "https://three.example/");
    assert_eq!(
        state.browser.active_tab().unwrap().url,
        "https://two.example/"
    );
    assert_eq!(
        state.browser.recent_tabs(),
        [tabs[1].id(), tabs[0].id(), tabs[2].id()]
    );
    state.browser.activate_tab(tabs[1].id());
    let tabs = state.browser.tabs();
    assert_eq!(
        state.browser.recent_tabs(),
        [tabs[1].id(), tabs[0].id(), tabs[2].id()]
    );
    assert!(tabs[0].engine.deferred_load);
    assert!(!tabs[1].engine.deferred_load);
    assert!(tabs[2].engine.deferred_load);
}
#[test]
fn restoring_an_empty_session_does_not_create_a_blank_tab() {
    let mut state = AppState::new(None);
    state.restore_session(&Session::new(Vec::new(), 0));
    assert!(state.browser.tabs().is_empty());
    assert!(!state.omnibox.open);
}
#[test]
fn a_window_with_no_active_tab_snapshots_and_restores_blank() {
    let mut state = AppState::new(Some("one.example"));
    state.browser.open_tab("two.example").unwrap();
    state.browser.show_no_tab();
    let session = state.session_snapshot();
    assert!(session.blank);
    assert_eq!(session.tabs.len(), 2);
    assert!(
        serde_json::to_string(&session)
            .unwrap()
            .contains("\"blank\":true"),
        "blank is written only when the window shows no tab"
    );

    let shown = AppState::new(Some("one.example")).session_snapshot();
    assert!(!shown.blank);
    assert!(
        !serde_json::to_string(&shown).unwrap().contains("blank"),
        "a shown window writes no blank flag"
    );

    let mut restored = AppState::new(None);
    restored.restore_session(&session);
    assert_eq!(restored.browser.tabs().len(), 2);
    assert!(restored.browser.active_tab().is_none());
    assert!(
        restored
            .browser
            .tabs()
            .iter()
            .all(|tab| tab.engine.deferred_load),
        "a blank window restores every tab deferred"
    );
    assert_eq!(restored.session_snapshot(), session);
}
#[test]
fn unsent_omnibox_text_is_not_part_of_the_session() {
    let mut state = AppState::new(None);
    state.open_omnibox(omnibox::Mode::New);
    state
        .omnibox
        .input
        .replace_text("typed but not submitted".to_owned());
    assert!(state.session_snapshot().tabs.is_empty());
}
#[test]
fn session_snapshot_keeps_order_and_active_index() {
    let mut state = AppState::new(Some("one.example"));
    state.browser.open_tab("two.example").unwrap();
    let third = state.browser.open_tab("three.example").unwrap();
    state.activate(third);

    let session = state.session_snapshot();

    assert_eq!(session.tabs[0].url, "https://one.example");
    assert_eq!(session.tabs[1].url, "https://two.example");
    assert_eq!(session.tabs[2].url, "https://three.example");
    assert_eq!(session.active_tab, 2);
}
#[test]
fn a_committed_reorder_is_saved_in_order_without_changing_the_active_tab() {
    let mut state = AppState::new(Some("one.example"));
    let first = state.browser.active_tab().unwrap().id();
    let second = state.browser.open_tab("two.example").unwrap();
    let third = state.browser.open_tab("three.example").unwrap();
    state.activate(second);

    state
        .commit_tab_move(first, TabSection::Regular, 2)
        .unwrap();

    assert_eq!(
        state.browser.tabs().iter().map(Tab::id).collect::<Vec<_>>(),
        [second, third, first]
    );
    assert_eq!(state.browser.active_tab().map(Tab::id), Some(second));
    let session = state.session_snapshot();
    assert_eq!(
        session
            .tabs
            .iter()
            .map(|tab| tab.url.as_str())
            .collect::<Vec<_>>(),
        [
            "https://two.example",
            "https://three.example",
            "https://one.example"
        ]
    );
    assert_eq!(session.active_tab, 0);
}

#[test]
fn a_private_window_does_not_stop_the_last_normal_window_from_restoring() {
    let _registry = super::session_registry_guard();
    let (root, paths, storage) = closed_window_storage("private-remains");
    let mut normal = window_with_tabs(&storage, "private-remains");
    let mut private = AppState::new_private_window_with_url("https://secret.example/");
    private.storage = Some(Arc::clone(&storage));
    register_test_window(normal.window_id);
    register_test_window(private.window_id);

    crate::app::window_closed(&mut normal, &mut Tx::default());
    storage.flush_on_close().expect("flush session writes");
    let (restore, urls) = restored_urls(&paths);
    assert!(restore);
    assert!(urls.contains(&"https://private-remains-a.example/".to_owned()));
    assert!(urls.contains(&"https://private-remains-b.example/".to_owned()));
    let after_normal = std::fs::read_to_string(&paths.session_file).expect("read session file");
    let writes = storage.queue_metrics().session_writes;

    crate::app::window_closed(&mut private, &mut Tx::default());
    storage.flush_on_close().expect("flush session writes");
    assert_eq!(
        storage.queue_metrics().session_writes,
        writes,
        "closing a private window writes no session"
    );
    let after_private = std::fs::read_to_string(&paths.session_file).expect("read session file");
    assert_eq!(after_private, after_normal);
    assert!(!after_private.contains("secret.example"));

    forget_registered(normal.window_id);
    drop(storage);
    std::fs::remove_dir_all(root).expect("remove profile");
}
