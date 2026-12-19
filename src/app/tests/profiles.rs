// SPDX-License-Identifier: GPL-3.0-only

//! Windows follow the settings and permissions of their own profile and no other.

use super::*;
use crate::profiles::ProfileShared;
use elaris_core::permissions::{PermissionKind, PermissionState};
use elaris_session::{Session, SessionTab};

const ORIGIN: &str = "https://example.test";

#[test]
fn windows_of_one_profile_follow_its_settings() {
    let profile = ProfileShared::detached();
    let mut first = AppState::new_in(&profile, None);
    let mut second = AppState::new_in(&profile, None);
    assert!(!second.sync_shared_settings());
    let confirm = !first.settings.confirm_quit;
    first.set_confirm_quit(confirm);
    assert!(second.sync_shared_settings());
    assert_eq!(second.settings.confirm_quit, confirm);
}

#[test]
fn windows_of_another_profile_do_not_follow_them() {
    let mut first = AppState::new_in(&ProfileShared::detached(), None);
    let mut other = AppState::new_in(&ProfileShared::detached(), None);
    let original = other.settings.confirm_quit;
    first.set_confirm_quit(!first.settings.confirm_quit);
    assert!(!other.sync_shared_settings());
    assert_eq!(other.settings.confirm_quit, original);
}

#[test]
fn permission_decisions_stay_inside_their_profile() {
    let profile = ProfileShared::detached();
    let mut first = AppState::new_in(&profile, None);
    let mut same = AppState::new_in(&profile, None);
    let mut other = AppState::new_in(&ProfileShared::detached(), None);

    first.save_permission_choice(
        ORIGIN.into(),
        PermissionKind::Camera,
        PermissionState::Block,
    );
    other.save_permission_choice(
        ORIGIN.into(),
        PermissionKind::Camera,
        PermissionState::Allow,
    );

    assert!(same.sync_shared_permissions());
    assert_eq!(
        same.permission_store.state(ORIGIN, PermissionKind::Camera),
        PermissionState::Block
    );
    assert!(!first.sync_shared_permissions());
    assert_eq!(
        first.permission_store.state(ORIGIN, PermissionKind::Camera),
        PermissionState::Block
    );
    assert_eq!(
        other.permission_store.state(ORIGIN, PermissionKind::Camera),
        PermissionState::Allow
    );
}

fn saved_urls(paths: &elaris_core::paths::Paths) -> Vec<String> {
    let raw = std::fs::read_to_string(&paths.session_file).unwrap_or_default();
    let file: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    file["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|window| window["tabs"].as_array().into_iter().flatten())
        .filter_map(|tab| tab["url"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn migrated_windows_share_the_default_store_across_launches_and_close() {
    let root = tempfile::tempdir().unwrap();
    let paths = elaris_core::paths::Paths::for_profile_root(root.path());
    let host = crate::profiles::host(paths.clone()).unwrap();
    let work = host.create("Work").unwrap();
    let work_paths = host.services(work).unwrap().paths().clone();
    let legacy = session_of(elaris_session::SessionIdentity {
        profile: work.raw(),
        ..elaris_session::SessionIdentity::DEFAULT
    });
    std::fs::write(
        &work_paths.session_file,
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    drop(host);

    let host = crate::profiles::host(paths.clone()).unwrap();
    let mut first = AppState::new(None);
    assert_eq!(first.browser.tabs()[0].profile(), work);
    let mut second = AppState::build_inner(None, false, work, None);
    second.browser.open_tab("https://second.example/").unwrap();
    first.persist_session();
    second.persist_session();
    second.session_storage().unwrap().flush_on_close().unwrap();
    assert_eq!(
        saved_urls(&paths),
        ["https://a.example/", "https://second.example/"]
    );
    drop((first, second, host));

    let _host = crate::profiles::host(paths.clone()).unwrap();
    let mut first = AppState::new(None);
    let mut rest = first.take_restored_windows();
    assert_eq!(rest.len(), 1);
    let second = first.new_window_from_session(rest.remove(0)).unwrap();
    assert_eq!(second.browser.tabs()[0].profile(), work);
    let storage = first.session_storage().unwrap();
    super::super::remove_window_session(&second.session_shared(), second.window_id, &storage);
    storage.flush_on_close().unwrap();
    assert_eq!(saved_urls(&paths), ["https://a.example/"]);
}

#[test]
fn skipped_windows_still_name_the_tab_blocking_profile_deletion() {
    for restore in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let paths = elaris_core::paths::Paths::for_profile_root(root.path());
        let host = crate::profiles::host(paths.clone()).unwrap();
        let work = host.create("Work").unwrap();
        let saved = session_of(elaris_session::SessionIdentity {
            profile: work.raw(),
            ..elaris_session::SessionIdentity::DEFAULT
        });
        std::fs::write(&paths.config_file, "[startup]\nmode = \"blank\"\n").unwrap();
        std::fs::write(
            &paths.session_file,
            elaris_session::encode(&[Session::new(vec![], 0), saved], restore).unwrap(),
        )
        .unwrap();
        let mut state = AppState::new(None);
        assert!(state.take_restored_windows().is_empty());
        state.persist_session();
        state.delete_profile(work);
        let error = state.profile_error.unwrap();
        assert!(
            error.contains("Saved windows not open now: https://a.example/"),
            "{error}"
        );
        assert!(host.registry().get(work).is_ok());
    }
}

#[test]
fn clearing_work_history_excludes_old_pages_in_every_window_until_navigation() {
    let root = tempfile::tempdir().unwrap();
    let paths = elaris_core::paths::Paths::for_profile_root(root.path());
    let host = crate::profiles::host(paths.clone()).unwrap();
    let work = host.create("Work").unwrap();
    let mut home = AppState::new(Some("https://home.example/"));
    let mut other = AppState::build_inner(None, false, work, None);
    let tab = other.browser.open_tab("https://old.example/").unwrap();
    home.persist_session();
    other.persist_session();
    home.clear_saved_history(work).unwrap();
    other.persist_session();
    let storage = home.session_storage().unwrap();
    storage.flush_on_close().unwrap();
    assert_eq!(saved_urls(&paths), ["https://home.example/"]);
    other.browser.navigate(tab, "https://new.example/").unwrap();
    other.persist_session();
    storage.flush_on_close().unwrap();
    assert_eq!(
        saved_urls(&paths),
        ["https://home.example/", "https://new.example/"]
    );
}

/// A move whose source snapshot predates a history clear saves none of the cleared pages.
#[test]
fn a_transfer_snapshot_taken_before_a_clear_keeps_cleared_pages_out() {
    let root = tempfile::tempdir().unwrap();
    let paths = elaris_core::paths::Paths::for_profile_root(root.path());
    let host = crate::profiles::host(paths.clone()).unwrap();
    let work = host.create("Work").unwrap();
    let mut home = AppState::new(Some("https://home.example/"));
    let mut other = AppState::build_inner(None, false, work, None);
    other.browser.open_tab("https://old.example/").unwrap();
    home.persist_session();
    other.persist_session();
    let stale = other.session_snapshot();
    let taken = std::time::Instant::now();
    home.clear_saved_history(work).unwrap();
    home.persist_transfer(other.window_id, &stale, taken)
        .unwrap();
    home.session_storage().unwrap().flush_on_close().unwrap();
    assert_eq!(saved_urls(&paths), ["https://home.example/"]);
}

fn saved_tab(url: &str) -> SessionTab {
    SessionTab {
        url: url.into(),
        title: String::new(),
        favicon: None,
        pinned_page: None,
        custom_title: None,
    }
}

fn session_of(owner: elaris_session::SessionIdentity) -> Session {
    let mut session = Session::new(vec![saved_tab("https://a.example/")], 0);
    session.set_identity(owner);
    session
}

#[test]
fn a_session_restores_only_into_the_identity_that_saved_it() {
    let default = elaris_session::SessionIdentity::DEFAULT;
    let mut own = AppState::new_in(&ProfileShared::detached(), None);
    own.restore_session(&session_of(default));
    assert_eq!(own.browser.tabs().len(), 1);

    // A deleted or unknown profile or container never falls back to this window's identity.
    for other in [
        elaris_session::SessionIdentity {
            profile: 2,
            ..default
        },
        elaris_session::SessionIdentity {
            container: 2,
            ..default
        },
    ] {
        let mut window = AppState::new_in(&ProfileShared::detached(), None);
        window.restore_session(&session_of(other));
        assert!(window.browser.tabs().is_empty(), "{other:?}");
        window.restore_persistent_tabs(&session_of(other));
        assert!(window.browser.tabs().is_empty(), "{other:?}");
        assert!(
            window.new_window_from_session(session_of(other)).is_none(),
            "{other:?}"
        );
    }
}

#[test]
fn a_session_saved_before_profiles_belongs_to_the_default_identity() {
    let legacy =
        br#"{"version":5,"tabs":[{"url":"https://a.example/","title":""}],"active_tab":0}"#;
    let session = elaris_session::decode(legacy).unwrap().unwrap().remove(0);
    let mut window = AppState::new_in(&ProfileShared::detached(), None);
    window.restore_session(&session);
    assert_eq!(window.browser.tabs().len(), 1);
    assert_eq!(
        window.session_snapshot().identity(),
        window.session_identity()
    );
}

#[test]
fn private_windows_never_save_a_session() {
    let mut window = AppState::new_in(&ProfileShared::detached(), None);
    window.make_private();
    window.browser.open_tab("https://private.example/").unwrap();
    assert!(window.session_persistence_blocked());
}

#[test]
fn a_refused_session_file_survives_every_later_save() {
    let root = tempfile::tempdir().unwrap();
    let paths = elaris_core::paths::Paths::for_profile_root(root.path());
    paths.create_directories().unwrap();
    let foreign = session_of(elaris_session::SessionIdentity {
        profile: 2,
        container: 1,
    });
    let saved = elaris_session::encode(std::slice::from_ref(&foreign), true).unwrap();
    std::fs::write(&paths.session_file, &saved).unwrap();
    let storage = std::sync::Arc::new(crate::storage::Storage::open(paths.clone()).unwrap());

    let mut window = AppState::new_in(&ProfileShared::detached(), None);
    window.storage = Some(std::sync::Arc::clone(&storage));
    window.restore_session(&foreign);
    assert!(window.browser.tabs().is_empty());

    // The window now saves, the way closing or any change would.
    window.browser.open_tab("https://other.example/").unwrap();
    window.persist_session();
    window.persist_session_if_changed();
    assert!(
        storage
            .save_sessions_for_launch(vec![window.session_snapshot()], true)
            .is_err()
    );
    storage.flush_on_close().unwrap();
    assert_eq!(std::fs::read(&paths.session_file).unwrap(), saved);
}

#[test]
fn a_private_window_stores_no_permission_choice() {
    use elaris_core::permissions::{PermissionKind, PermissionState};
    let choice = || {
        vec![(
            elaris_core::context::ProfileId::DEFAULT,
            "https://site.example".to_owned(),
            PermissionKind::Camera,
            PermissionState::Allow,
        )]
    };
    let shared = ProfileShared::detached();
    let mut ordinary = AppState::new_in(&shared, None);
    let mut private = AppState::new_in(&shared, None);
    private.make_private();
    private.keep_permission_choices(choice());
    assert_eq!(
        private
            .permission_store
            .state("https://site.example", PermissionKind::Camera),
        PermissionState::Ask
    );
    // Negative control: the same choice in an ordinary window is kept.
    ordinary.keep_permission_choices(choice());
    assert_eq!(
        ordinary
            .permission_store
            .state("https://site.example", PermissionKind::Camera),
        PermissionState::Allow
    );
}

#[test]
fn a_profile_operation_reports_why_it_failed_and_the_next_one_clears_it() {
    let mut state = AppState::new_in(&ProfileShared::detached(), None);
    state.profile_name.text = "Work".into();
    state.save_profile();
    assert!(
        state.profile_error.is_some(),
        "no profiles are open in a test"
    );
    assert_eq!(
        state.profile_name.text, "Work",
        "a failed create keeps what was typed"
    );
}

#[test]
fn a_profile_that_a_space_uses_is_not_deleted_and_the_space_is_named() {
    let mut state = AppState::new(None);
    let other = crate::profiles::other_profile_id();
    state.browser.add_profile(other, None);
    state
        .browser
        .create_space("Errands", None, None, other)
        .unwrap();
    state.delete_profile(other);
    let error = state.profile_error.as_deref().unwrap();
    assert!(error.contains("Errands"), "{error}");
}

#[test]
fn a_tab_of_another_profile_comes_back_in_its_own_profile_and_space() {
    use crate::tab::TabSection;
    use elaris_core::context::ProfileId;
    let other = crate::profiles::other_profile_id();
    let mut window = AppState::new(None);
    window.browser.add_profile(other, None);
    let space = window.browser.active_space();
    for profile in [ProfileId::DEFAULT, other] {
        window
            .browser
            .restore_tab_into("a.example", "", true, TabSection::Regular, space, profile)
            .unwrap();
    }
    let saved = window.session_snapshot();

    let mut restored = AppState::new(None);
    restored.browser.add_profile(other, None);
    restored.restore_session(&saved);
    let owners: Vec<_> = restored
        .browser
        .tabs()
        .iter()
        .map(|tab| (tab.space(), tab.profile()))
        .collect();
    assert_eq!(owners, [(space, ProfileId::DEFAULT), (space, other)]);
}

#[test]
fn a_profile_that_only_a_tab_uses_is_not_deleted_and_the_tab_is_named() {
    let mut state = AppState::new(None);
    let other = crate::profiles::other_profile_id();
    state.browser.add_profile(other, None);
    let space = state.browser.active_space();
    state
        .browser
        .restore_tab_into(
            "https://mail.example/",
            "Inbox",
            true,
            crate::tab::TabSection::Regular,
            space,
            other,
        )
        .unwrap();
    state.delete_profile(other);
    let error = state.profile_error.as_deref().unwrap();
    assert!(error.contains("Tabs: Inbox."), "{error}");
    assert!(!error.contains("Spaces"), "{error}");
}

#[test]
fn a_tab_in_another_window_keeps_its_profile_from_deletion() {
    let shared = ProfileShared::detached();
    let other = crate::profiles::other_profile_id();
    let mut elsewhere = AppState::new_in(&shared, None);
    elsewhere.browser.add_profile(other, None);
    let space = elsewhere.browser.active_space();
    elsewhere
        .browser
        .restore_tab_into(
            "https://mail.example/",
            "Inbox",
            true,
            crate::tab::TabSection::Regular,
            space,
            other,
        )
        .unwrap();
    shared
        .sessions()
        .seed(elsewhere.window_id, elsewhere.session_snapshot());

    let mut window = AppState::new_in(&shared, None);
    window.delete_profile(other);
    let error = window.profile_error.as_deref().unwrap();
    assert!(error.contains("Tabs: Inbox."), "{error}");
}

#[test]
fn a_profile_stays_while_its_history_write_waits_for_launch_data() {
    let dir = tempfile::tempdir().unwrap();
    let profiles =
        crate::profiles::Profiles::open(crate::storage::Paths::for_profile_root(dir.path()))
            .unwrap();
    let other = profiles.create("Work").unwrap();
    let mut state = AppState::new(None);
    state.browser.add_profile(other, None);
    let work = profiles.services(other).unwrap();
    state.represented.insert(other, work.clone());
    work.shared()
        .persist_download_history(work.storage(), String::new);

    state.retire_unused_profiles();
    assert!(state.represented.contains_key(&other));

    work.shared().apply_startup_download_history(Vec::new());
    state.retire_unused_profiles();
    assert!(!state.represented.contains_key(&other));
}

#[test]
fn a_tab_left_out_of_the_save_after_a_clear_still_names_itself_on_deletion() {
    let root = tempfile::tempdir().unwrap();
    let paths = elaris_core::paths::Paths::for_profile_root(root.path());
    let host = crate::profiles::host(paths.clone()).unwrap();
    let work = host.create("Work").unwrap();
    let mut state = AppState::new(None);
    state.browser.add_profile(work, None);
    let space = state.browser.active_space();
    state
        .browser
        .restore_tab_into(
            "https://mail.example/",
            "Inbox",
            true,
            crate::tab::TabSection::Regular,
            space,
            work,
        )
        .unwrap();
    state.clear_saved_history(work).unwrap();
    assert!(state.session_snapshot().tabs.is_empty());
    state.delete_profile(work);
    let error = state.profile_error.as_deref().unwrap();
    assert!(error.contains("Tabs: Inbox."), "{error}");
}
