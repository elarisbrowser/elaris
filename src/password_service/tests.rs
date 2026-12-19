// SPDX-License-Identifier: GPL-3.0-only

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use elaris::passwords::{Secret, Vault, crypto};
use elaris_ui::credentials::Credentials;

use super::{PasswordService, PasswordStatus, Pending, Reply, key_account, key_of, key_service};

const ORIGIN: &str = "https://a.example";
const PASSWORD: &str = "correct-horse-battery";

/// The credential store service holding the key of the vault file at `file`.
fn key_service_of(file: &Path) -> Option<String> {
    key_of(file).map(|key| key.service)
}

fn file_in(dir: &Path) -> PathBuf {
    dir.join("passwords.bin")
}

/// A service over a test's in-memory store, which production refuses.
fn service(dir: &Path, store: &Credentials) -> Arc<PasswordService> {
    PasswordService::with_memory_store(file_in(dir), store.clone())
}

/// Waits for the service to settle; `flush` covers the queued open, the poll guards against a
/// slow thread.
fn settled(service: &PasswordService) -> PasswordStatus {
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

/// Opens the service and waits for it to settle.
fn opened(service: &PasswordService) -> PasswordStatus {
    service.open();
    settled(service)
}

fn save_ann(service: &PasswordService) -> Reply {
    let reply = service.change(|vault| {
        vault.save(ORIGIN, "ann", Secret::new(PASSWORD.to_owned()), 1);
    });
    service.flush();
    reply
}

/// Saves a login with a service of its own, which lets go of the file once it is dropped.
fn saved_ann(dir: &Path, store: &Credentials) {
    let service = service(dir, store);
    assert_eq!(save_ann(&service).get(), Some(&Ok(())));
}

fn stored_key(store: &Credentials, dir: &Path) -> [u8; 32] {
    let service = key_service_of(&file_in(dir)).expect("a vault file");
    let credential = store.read(&service).unwrap().expect("key stored");
    assert_eq!(credential.account(), key_account(&file_in(dir)));
    assert!(credential.account().starts_with("vault-key "));
    credential.secret().try_into().expect("32-byte key")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn unreadable(status: PasswordStatus) -> String {
    match status {
        PasswordStatus::Unreadable(reason) => reason,
        other => panic!("expected an unreadable vault, got {other:?}"),
    }
}

fn assert_keeps_file(dir: &Path, store: &Credentials) -> String {
    let before = std::fs::read(file_in(dir)).unwrap();
    let service = service(dir, store);
    let reason = unreadable(opened(&service));
    assert_eq!(service.read(|vault| vault.logins().len()), None);
    let reply = save_ann(&service);
    assert_eq!(reply.get(), Some(&Err(reason.clone())));
    assert_eq!(std::fs::read(file_in(dir)).unwrap(), before);
    reason
}

#[test]
fn opening_is_lazy() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path(), &Credentials::memory());
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Closed);
    assert_eq!(service.read(|vault| vault.logins().len()), None);
}

#[test]
fn no_file_is_ready_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path(), &Credentials::memory());
    assert_eq!(opened(&service), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(0));
    assert!(!file_in(dir.path()).exists());
}

#[test]
fn first_save_creates_key_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    let revision = service.revision();
    assert_eq!(save_ann(&service).get(), Some(&Ok(())));
    assert!(service.revision() > revision);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(1));

    let bytes = std::fs::read(file_in(dir.path())).unwrap();
    assert!(bytes.starts_with(b"ELPW\x01"));
    assert!(!contains(&bytes, b"ann"));
    assert!(!contains(&bytes, PASSWORD.as_bytes()));
    let key = stored_key(&store, dir.path());
    assert_ne!(key, [0; 32]);
    let plain = crypto::open(&key, &bytes).unwrap();
    assert_eq!(Vault::decode(&plain).unwrap().logins().len(), 1);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [file_in(dir.path()), dir.path().join("passwords.lock")] {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        }
    }
}

#[test]
fn change_before_open_waits_for_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let service = service(dir.path(), &store);
    let reply = service.change(|vault| {
        vault.save(ORIGIN, "bob", Secret::new("other".to_owned()), 2);
    });
    service.flush();
    assert_eq!(reply.get(), Some(&Ok(())));
    assert_eq!(service.status(), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(2));
}

#[test]
fn reopen_reads_saved_logins() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let service = service(dir.path(), &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    let logins = service
        .read(|vault| {
            vault
                .logins_for(ORIGIN)
                .map(|login| {
                    let password = login.password.unseal();
                    (login.username.clone(), password.expose().to_owned())
                })
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(logins, [("ann".to_owned(), PASSWORD.to_owned())]);
}

#[test]
fn open_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path(), &Credentials::memory());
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
    saved_ann(dir.path(), &store);
    let key = key_service_of(&file_in(dir.path())).unwrap();
    store.write(&key, "vault-key", &[9; 32]).unwrap();
    assert_keeps_file(dir.path(), &store);
}

#[test]
fn missing_key_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let key = key_service_of(&file_in(dir.path())).unwrap();
    store.delete(&key).unwrap();
    let reason = assert_keeps_file(dir.path(), &store);
    assert!(reason.contains("missing"), "{reason}");
    assert!(store.read(&key).unwrap().is_none());
}

#[test]
fn corrupt_file_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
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
    saved_ann(dir.path(), &store);
    let bytes = std::fs::read(file_in(dir.path())).unwrap();
    let id = crypto::vault_id(&bytes).unwrap();
    let key = stored_key(&store, dir.path());
    let newer = br#"{"version":2,"logins":[],"never":[],"next_id":1}"#;
    std::fs::write(file_in(dir.path()), crypto::seal(&key, &id, newer)).unwrap();
    let reason = assert_keeps_file(dir.path(), &store);
    assert!(reason.contains("newer"), "{reason}");
}

#[test]
fn production_refuses_a_store_that_forgets_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    assert!(!store.is_persistent());
    let service = PasswordService::new(file_in(dir.path()), store.clone());
    let unavailable = PasswordStatus::Unavailable(
        "the system keyring is not available in this session".to_owned(),
    );
    assert_eq!(opened(&service), unavailable);
    assert!(save_ann(&service).get().is_some_and(Result::is_err));
    service.retry();
    assert_eq!(settled(&service), unavailable);
    assert!(!file_in(dir.path()).exists());
}

#[test]
fn each_vault_has_its_own_key() {
    let (first_dir, second_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = Credentials::memory();
    let first = service(first_dir.path(), &store);
    let second = service(second_dir.path(), &store);
    assert_eq!(opened(&first), PasswordStatus::Ready);
    assert_eq!(opened(&second), PasswordStatus::Ready);
    save_ann(&first);
    second.change(|vault| {
        vault.save(ORIGIN, "bob", Secret::new("other".to_owned()), 1);
    });
    second.flush();
    drop((first, second));

    assert_ne!(
        key_service_of(&file_in(first_dir.path())),
        key_service_of(&file_in(second_dir.path()))
    );
    assert_ne!(
        stored_key(&store, first_dir.path()),
        stored_key(&store, second_dir.path())
    );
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
    for (dir, name) in [(&first_dir, "ann"), (&second_dir, "bob")] {
        let reopened = service(dir.path(), &store);
        assert_eq!(opened(&reopened), PasswordStatus::Ready);
        assert_eq!(names(&reopened), [name]);
    }
}

#[test]
fn key_service_names_the_vault() {
    assert_eq!(
        key_service(&[0xab; crypto::VAULT_ID_LEN]),
        format!("org.elarisbrowser.Elaris.passwords.{}", "ab".repeat(16))
    );
}

#[test]
fn a_second_service_over_the_same_file_is_in_use_until_the_first_goes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let first = service(dir.path(), &store);
    assert_eq!(opened(&first), PasswordStatus::Ready);
    save_ann(&first);
    let second = service(dir.path(), &store);
    assert_eq!(opened(&second), PasswordStatus::InUse);
    assert!(save_ann(&second).get().is_some_and(Result::is_err));
    let cleared = second.clear();
    second.flush();
    assert!(cleared.get().is_some_and(Result::is_err));
    assert!(file_in(dir.path()).exists());

    drop(first);
    second.retry();
    assert_eq!(settled(&second), PasswordStatus::Ready);
    assert_eq!(second.read(|vault| vault.logins().len()), Some(1));
}

#[cfg(unix)]
#[test]
fn a_failed_write_takes_the_change_back_and_says_why() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        // Root writes into a read-only directory anyway.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let vault_dir = dir.path().join("vault");
    std::fs::create_dir(&vault_dir).unwrap();
    let store = Credentials::memory();
    let service = service(&vault_dir, &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o500)).unwrap();

    let reply = save_ann(&service);

    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let Some(Err(reason)) = reply.get() else {
        panic!("the write failed, so the save must fail: {:?}", reply.get());
    };
    assert!(reason.contains("can't be written"), "{reason}");
    assert_eq!(service.status(), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(0));
    assert_eq!(save_ann(&service).get(), Some(&Ok(())));
}

#[test]
fn clear_removes_the_file_its_key_and_leftovers_without_opening() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let key = key_service_of(&file_in(dir.path())).unwrap();
    let leftover = dir.path().join(".passwords-1-2-3.tmp");
    std::fs::write(&leftover, b"partial").unwrap();

    let service = service(dir.path(), &store);
    let reply = service.clear();
    service.flush();

    assert_eq!(reply.get(), Some(&Ok(())));
    assert_eq!(service.status(), PasswordStatus::Closed);
    assert!(!file_in(dir.path()).exists());
    assert!(!leftover.exists());
    assert!(store.read(&key).unwrap().is_none());
    assert_eq!(opened(&service), PasswordStatus::Ready);
    assert_eq!(service.read(|vault| vault.logins().len()), Some(0));
}

#[test]
fn clearing_an_unreadable_vault_starts_afresh_under_a_new_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let old_key = key_service_of(&file_in(dir.path())).unwrap();
    store.write(&old_key, "vault-key", &[9; 32]).unwrap();
    let service = service(dir.path(), &store);
    unreadable(opened(&service));

    let reply = service.clear();
    service.flush();
    assert_eq!(reply.get(), Some(&Ok(())));
    assert_eq!(opened(&service), PasswordStatus::Ready);
    assert_eq!(save_ann(&service).get(), Some(&Ok(())));

    let new_key = key_service_of(&file_in(dir.path())).unwrap();
    assert_ne!(new_key, old_key);
    assert!(store.read(&old_key).unwrap().is_none());
    drop(service);
    let reopened = self::service(dir.path(), &store);
    assert_eq!(opened(&reopened), PasswordStatus::Ready);
    assert_eq!(reopened.read(|vault| vault.logins().len()), Some(1));
}

#[test]
fn an_open_vault_cleared_counts_a_generation_and_keeps_ids() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let service = service(dir.path(), &store);
    assert_eq!(opened(&service), PasswordStatus::Ready);
    save_ann(&service);
    let before = service.read(Vault::generation).unwrap();
    service.clear();
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Ready);
    assert_eq!(service.read(Vault::generation), Some(before + 1));
    let id = Arc::new(OnceLock::new());
    let saved = Arc::clone(&id);
    service.change(move |vault| {
        let _ = saved.set(vault.save(ORIGIN, "ann", Secret::new("p".to_owned()), 2));
    });
    service.flush();
    assert_eq!(id.get(), Some(&2), "ids are not reused after a clear");
}

#[test]
fn opening_removes_leftover_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let leftover = dir.path().join(".passwords-9-9-9.tmp");
    let other = dir.path().join(".history-9-9-9.tmp");
    std::fs::write(&leftover, b"partial").unwrap();
    std::fs::write(&other, b"not ours").unwrap();
    let service = service(dir.path(), &Credentials::memory());
    assert_eq!(opened(&service), PasswordStatus::Ready);
    assert!(!leftover.exists());
    assert!(other.exists());
}

#[test]
fn pending_writes_are_waited_for_until_a_deadline() {
    let pending = Pending::default();
    assert!(pending.wait_until(Instant::now()));
    pending.start();
    let started = Instant::now();
    assert!(!pending.wait_until(Instant::now() + Duration::from_millis(50)));
    assert!(started.elapsed() < Duration::from_secs(2));
    let pending = Arc::new(pending);
    let finisher = Arc::clone(&pending);
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        finisher.finish();
    });
    assert!(pending.wait_until(Instant::now() + Duration::from_secs(5)));
    thread.join().unwrap();
}

#[test]
fn a_copied_profile_shares_the_key_but_never_deletes_it() {
    let original = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(original.path(), &store);
    std::fs::copy(file_in(original.path()), file_in(copy.path())).unwrap();
    let key = key_service_of(&file_in(original.path())).unwrap();

    let copied = service(copy.path(), &store);
    assert_eq!(opened(&copied), PasswordStatus::Ready);
    let reply = copied.clear();
    copied.flush();
    assert_eq!(reply.get(), Some(&Ok(())));
    assert!(!file_in(copy.path()).exists());
    assert!(
        store.read(&key).unwrap().is_some(),
        "the original's key stays"
    );
    drop(copied);

    let first = service(original.path(), &store);
    assert_eq!(opened(&first), PasswordStatus::Ready);
    assert_eq!(first.read(|vault| vault.logins().len()), Some(1));
    let reply = first.clear();
    first.flush();
    assert_eq!(reply.get(), Some(&Ok(())));
    assert!(
        store.read(&key).unwrap().is_none(),
        "the original deletes its own key"
    );
}

#[test]
fn a_key_from_before_its_account_named_the_file_is_still_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(dir.path(), &store);
    let key = key_service_of(&file_in(dir.path())).unwrap();
    let secret = stored_key(&store, dir.path());
    store.write(&key, "vault-key", &secret).unwrap();
    let service = service(dir.path(), &store);
    let reply = service.clear();
    service.flush();
    assert_eq!(reply.get(), Some(&Ok(())));
    assert!(store.read(&key).unwrap().is_none());
}

#[test]
fn deleting_a_copied_profile_keeps_the_original_key() {
    let original = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    saved_ann(original.path(), &store);
    std::fs::copy(file_in(original.path()), file_in(copy.path())).unwrap();
    let key = key_of(&file_in(copy.path())).unwrap();
    super::delete_owned_key(&store, &key).unwrap();
    assert!(store.read(&key.service).unwrap().is_some());
    let own = key_of(&file_in(original.path())).unwrap();
    super::delete_owned_key(&store, &own).unwrap();
    assert!(store.read(&own.service).unwrap().is_none());
}

#[test]
fn opening_if_saved_asks_the_store_only_when_a_vault_file_exists() {
    let dir = tempfile::tempdir().unwrap();
    let store = Credentials::memory();
    let empty = service(dir.path(), &store);
    empty.open_if_saved();
    empty.flush();
    assert_eq!(empty.status(), PasswordStatus::Closed);
    drop(empty);

    saved_ann(dir.path(), &store);
    let saved = service(dir.path(), &store);
    saved.open_if_saved();
    assert_eq!(settled(&saved), PasswordStatus::Ready);
    assert_eq!(saved.read(|vault| vault.logins().len()), Some(1));
}
