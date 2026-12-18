// SPDX-License-Identifier: GPL-3.0-only

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use elaris::passwords::{Secret, Vault, crypto};
use elaris_core::context::ProfileId;
use elaris_core::paths::Paths;
use elaris_core::profiles::ProfileRegistry;
use elaris_ui::credentials::Credentials;

use super::{PasswordService, PasswordStatus, key_service};

const ORIGIN: &str = "https://a.example";
const PASSWORD: &str = "correct-horse-battery";

fn file_in(dir: &Path) -> PathBuf {
    dir.join("passwords.bin")
}

/// A service over a test's in-memory store, which production refuses.
fn service(dir: &Path, profile: ProfileId, store: &Credentials) -> Arc<PasswordService> {
    PasswordService::with_memory_store(file_in(dir), profile, store.clone())
}

/// Opens the service and waits for it to settle; `flush` covers the queued open, the poll guards
/// against a slow thread.
fn opened(service: &PasswordService) -> PasswordStatus {
    service.open();
    service.flush();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = service.status();
        if !matches!(status, PasswordStatus::Closed | PasswordStatus::Opening)
            || Instant::now() > deadline
        {
            return status;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn save_ann(service: &PasswordService) {
    service.change(|vault| {
        vault.save(ORIGIN, "ann", Secret::new(PASSWORD.to_owned()), 1);
    });
    service.flush();
}

fn stored_key(store: &Credentials, profile: ProfileId) -> [u8; 32] {
    let credential = store
        .read(&key_service(profile))
        .unwrap()
        .expect("key stored");
    assert_eq!(credential.account(), "vault-key");
    credential.secret().try_into().expect("32-byte key")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn assert_keeps_file(dir: &Path, store: &Credentials) {
    let before = std::fs::read(file_in(dir)).unwrap();
    let service = service(dir, ProfileId::DEFAULT, store);
    assert!(matches!(opened(&service), PasswordStatus::Unavailable(_)));
    assert_eq!(service.read(|vault| vault.logins().len()), None);
    save_ann(&service);
    assert!(matches!(service.status(), PasswordStatus::Unavailable(_)));
    assert_eq!(std::fs::read(file_in(dir)).unwrap(), before);
}

#[test]
fn opening_is_lazy() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Closed);
    assert_eq!(service.read(|vault| vault.logins().len()), None);
}

#[test]
fn no_file_and_no_key_is_ready_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(0));
    assert!(!file_in(dir.path()).exists());
    assert!(
        store
            .read(&key_service(ProfileId::DEFAULT))
            .unwrap()
            .is_none()
    );
}

#[test]
fn first_save_creates_key_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    let revision = service.revision();
    save_ann(&service);
    assert!(service.revision() > revision);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(1));

    let bytes = std::fs::read(file_in(dir.path())).unwrap();
    assert!(bytes.starts_with(b"ELPW\x01"));
    assert!(!contains(&bytes, b"ann"));
    assert!(!contains(&bytes, PASSWORD.as_bytes()));
    let key = stored_key(&store, ProfileId::DEFAULT);
    assert_ne!(key, [0; 32]);
    let plain = crypto::open(&key, &bytes).unwrap();
    assert_eq!(Vault::decode(&plain).unwrap().logins().len(), 1);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file_in(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn change_before_open_waits_for_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    service.change(|vault| {
        vault.save(ORIGIN, "bob", Secret::new("other".to_owned()), 2);
    });
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(2));
}

#[test]
fn reopen_reads_saved_logins() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    let logins = service
        .read(|vault| {
            vault
                .logins_for(ORIGIN)
                .map(|login| (login.username.clone(), login.password.expose().to_owned()))
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(logins, [("ann".to_owned(), PASSWORD.to_owned())]);
}

#[test]
fn open_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    save_ann(&service);
    let revision = service.revision();
    service.open();
    service.open();
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Ready);
    assert_eq!(service.revision(), revision);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(1));
}

#[test]
fn wrong_key_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    store
        .write(&key_service(ProfileId::DEFAULT), "vault-key", &[9; 32])
        .unwrap();
    assert_keeps_file(dir.path(), &store);
}

#[test]
fn missing_key_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    store.delete(&key_service(ProfileId::DEFAULT)).unwrap();
    assert_keeps_file(dir.path(), &store);
    assert!(
        store
            .read(&key_service(ProfileId::DEFAULT))
            .unwrap()
            .is_none()
    );
}

#[test]
fn corrupt_file_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    let mut bytes = std::fs::read(file_in(dir.path())).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(file_in(dir.path()), &bytes).unwrap();
    assert_keeps_file(dir.path(), &store);
}

#[test]
fn newer_version_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    save_ann(&service(dir.path(), ProfileId::DEFAULT, &store));
    let key = stored_key(&store, ProfileId::DEFAULT);
    let newer = br#"{"version":2,"logins":[],"never":[],"next_id":1}"#;
    std::fs::write(file_in(dir.path()), crypto::seal(&key, newer)).unwrap();
    assert_keeps_file(dir.path(), &store);
    let status = service(dir.path(), ProfileId::DEFAULT, &store);
    let PasswordStatus::Unavailable(reason) = opened(&status) else {
        panic!("newer file opened");
    };
    assert!(reason.contains("newer"), "{reason}");
}

#[test]
fn unreadable_store_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    // The service name is empty: the store refuses it as it would refuse a locked or missing store.
    let service =
        PasswordService::with_key_service(file_in(dir.path()), String::new(), store.clone(), false);
    let PasswordStatus::Unavailable(reason) = opened(&service) else {
        panic!("opened without a store");
    };
    assert!(!reason.is_empty());
    save_ann(&service);
    assert!(!file_in(dir.path()).exists());
}

#[test]
fn production_refuses_a_store_that_forgets_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    assert!(!store.is_persistent());
    let service = PasswordService::new(file_in(dir.path()), ProfileId::DEFAULT, store.clone());
    assert_eq!(
        opened(&service),
        PasswordStatus::Unavailable(
            "the system keyring is not available in this session".to_owned()
        )
    );
    save_ann(&service);
    assert!(matches!(service.status(), PasswordStatus::Unavailable(_)));
    assert!(!file_in(dir.path()).exists());
    assert!(
        store
            .read(&key_service(ProfileId::DEFAULT))
            .unwrap()
            .is_none()
    );
}

#[test]
fn profiles_do_not_share_vaults() {
    let root = tempfile::tempdir().unwrap();
    let registry = ProfileRegistry::open(Paths::for_profile_root(root.path())).unwrap();
    let other = registry.create("Other").unwrap();
    let (first_dir, second_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = Credentials::memory();
    let first = service(first_dir.path(), ProfileId::DEFAULT, &store);
    let second = service(second_dir.path(), other, &store);
    assert_eq!(opened(&first), PasswordStatus::Ready);
    assert_eq!(opened(&second), PasswordStatus::Ready);
    save_ann(&first);
    second.change(|vault| {
        vault.save(ORIGIN, "bob", Secret::new("other".to_owned()), 1);
    });
    second.flush();

    let names = |service: &PasswordService| {
        service
            .read(|vault| {
                vault
                    .logins()
                    .iter()
                    .map(|login| login.username.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    assert_eq!(names(&first), ["ann"]);
    assert_eq!(names(&second), ["bob"]);
    assert_ne!(
        stored_key(&store, ProfileId::DEFAULT),
        stored_key(&store, other)
    );
    for (dir, profile, name) in [
        (&first_dir, ProfileId::DEFAULT, "ann"),
        (&second_dir, other, "bob"),
    ] {
        let reopened = service(dir.path(), profile, &store);
        assert_eq!(opened(&reopened), PasswordStatus::Ready);
        assert_eq!(names(&reopened), [name]);
    }
}

#[test]
fn key_service_names_the_profile() {
    assert_eq!(
        key_service(ProfileId::DEFAULT),
        "org.elarisbrowser.Elaris.passwords.1"
    );
}

#[test]
fn quit_flush_gives_up_on_a_stuck_worker() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), ProfileId::DEFAULT, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    // The worker blocks as it would behind a keyring prompt, until the test lets it go.
    let (release, held) = std::sync::mpsc::channel::<()>();
    service.change(move |_| {
        let _ = held.recv();
    });

    let started = Instant::now();
    let flushed = service.flush_within(Duration::from_millis(50));

    assert!(flushed.is_err(), "a stuck worker times the flush out");
    assert!(started.elapsed() < Duration::from_secs(2));
    release.send(()).unwrap();
    assert_eq!(service.flush_within(Duration::from_secs(5)), Ok(()));
}

#[test]
fn quit_flush_without_a_worker_returns_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path(), ProfileId::DEFAULT, &Credentials::memory());
    assert_eq!(service.flush_on_close(), Ok(()));
}
