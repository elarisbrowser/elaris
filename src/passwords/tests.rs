// SPDX-License-Identifier: GPL-3.0-only

use super::{Login, SaveOffer, Secret, Vault, VaultError, crypto};

const ORIGIN: &str = "https://a.example";

fn secret(value: &str) -> Secret {
    Secret::new(value.to_owned())
}

fn vault_with(username: &str, password: &str) -> (Vault, u64) {
    let mut vault = Vault::default();
    let id = vault.save(ORIGIN, username, secret(password), 1);
    (vault, id)
}

#[test]
fn secret_debug_is_redacted() {
    assert_eq!(format!("{:?}", secret("hunter2")), "Secret([redacted])");
}

#[test]
fn login_debug_is_redacted() {
    let (vault, _) = vault_with("ann", "hunter2");
    assert!(!format!("{vault:?}").contains("hunter2"));
}

#[test]
fn logins_match_exact_origin_only() {
    let (vault, _) = vault_with("ann", "p");
    for other in [
        "http://a.example",
        "https://a.example:8443",
        "https://sub.a.example",
        "https://a.example.evil",
    ] {
        assert_eq!(vault.logins_for(other).count(), 0, "{other}");
    }
    assert_eq!(vault.logins_for(ORIGIN).count(), 1);
}

#[test]
fn logins_for_sorts_by_username() {
    let mut vault = Vault::default();
    vault.save(ORIGIN, "zed", secret("p"), 1);
    vault.save(ORIGIN, "ann", secret("p"), 1);
    let names: Vec<_> = vault
        .logins_for(ORIGIN)
        .map(|l| l.username.as_str())
        .collect();
    assert_eq!(names, ["ann", "zed"]);
}

#[test]
fn decide_new_login_offers_save() {
    let offer = Vault::default().decide(ORIGIN, "ann", &secret("p"));
    assert_eq!(offer, SaveOffer::Save);
}

#[test]
fn decide_identical_login_offers_nothing() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("p")),
        SaveOffer::Nothing
    );
}

#[test]
fn decide_changed_password_offers_update() {
    let (vault, id) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("q")),
        SaveOffer::Update { id }
    );
}

#[test]
fn decide_new_username_offers_save() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(vault.decide(ORIGIN, "bob", &secret("p")), SaveOffer::Save);
}

#[test]
fn decide_empty_password_offers_nothing() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(vault.decide(ORIGIN, "ann", &secret("")), SaveOffer::Nothing);
    assert_eq!(
        Vault::default().decide(ORIGIN, "ann", &secret("")),
        SaveOffer::Nothing
    );
}

#[test]
fn decide_never_site_offers_nothing() {
    let mut vault = Vault::default();
    vault.never(ORIGIN);
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("p")),
        SaveOffer::Nothing
    );
    assert_eq!(
        vault.decide("https://b.example", "ann", &secret("p")),
        SaveOffer::Save
    );
}

#[test]
fn save_existing_username_replaces_password() {
    let mut vault = Vault::default();
    let first = vault.save(ORIGIN, "ann", secret("p"), 1);
    let second = vault.save(ORIGIN, "ann", secret("q"), 5);
    assert_eq!(first, second);
    assert_eq!(vault.logins().len(), 1);
    let login = &vault.logins()[0];
    assert_eq!(login.password, secret("q"));
    assert_eq!((login.created_ms, login.updated_ms), (1, 5));
}

#[test]
fn edit_and_delete_by_id() {
    let (mut vault, id) = vault_with("ann", "p");
    assert!(vault.edit(id, "anna", secret("q"), 9));
    let login = &vault.logins()[0];
    assert_eq!((login.username.as_str(), login.updated_ms), ("anna", 9));
    assert_eq!(login.password, secret("q"));
    assert!(!vault.edit(id + 1, "x", secret("y"), 9));

    assert!(vault.delete(id));
    assert!(!vault.delete(id));
    assert!(vault.logins().is_empty());
}

#[test]
fn restore_puts_a_deleted_login_back_under_a_new_id() {
    let (mut vault, id) = vault_with("ann", "p");
    vault.edit(id, "ann", secret("q"), 5);
    let login = vault.logins()[0].clone();
    vault.delete(id);

    let restored = vault.restore(login.clone()).expect("restored");
    assert!(restored > id, "a new id");
    assert_eq!(
        vault.logins(),
        [Login {
            id: restored,
            ..login.clone()
        }]
    );

    // A login saved under the username since keeps its place.
    vault.delete(restored);
    vault.save(ORIGIN, "ann", secret("r"), 7);
    assert_eq!(vault.restore(login), None);
    assert_eq!(vault.logins().len(), 1);
    assert_eq!(vault.logins()[0].password, secret("r"));
}

#[test]
fn ids_are_never_reused() {
    let (mut vault, id) = vault_with("ann", "p");
    vault.delete(id);
    assert!(vault.save(ORIGIN, "ann", secret("p"), 2) > id);
}

#[test]
fn never_list_add_and_forget() {
    let mut vault = Vault::default();
    vault.never(ORIGIN);
    assert!(vault.is_never(ORIGIN));
    assert_eq!(vault.never_list().collect::<Vec<_>>(), [ORIGIN]);
    assert!(vault.forget_never(ORIGIN));
    assert!(!vault.forget_never(ORIGIN));
}

#[test]
fn clear_drops_logins_and_never_list() {
    let (mut vault, _) = vault_with("ann", "p");
    vault.never("https://b.example");
    vault.clear();
    assert!(vault.logins().is_empty());
    assert_eq!(vault.never_list().count(), 0);
}

#[test]
fn encode_decode_round_trip() {
    let (mut vault, _) = vault_with("ann", "p");
    vault.save("https://b.example", "bob", secret("q"), 2);
    vault.never("https://c.example");
    let decoded = Vault::decode(&vault.encode()).expect("round trip");
    assert_eq!(decoded, vault);
    assert_eq!(decoded.logins().len(), 2);
    assert!(decoded.is_never("https://c.example"));
    let mut decoded = decoded;
    assert_eq!(decoded.save("https://d.example", "dan", secret("r"), 3), 3);
}

#[test]
fn decode_newer_version_is_refused() {
    let bytes = br#"{"version":2,"logins":[],"never":[],"next_id":1,"extra":true}"#;
    assert_eq!(Vault::decode(bytes), Err(VaultError::NewerVersion(2)));
}

#[test]
fn decode_garbage_is_corrupt() {
    assert_eq!(Vault::decode(b"not json"), Err(VaultError::Corrupt));
    assert_eq!(Vault::decode(br#"{"version":1}"#), Err(VaultError::Corrupt));
    assert_eq!(
        Vault::decode(br#"{"version":0,"logins":[],"never":[],"next_id":1}"#),
        Err(VaultError::Corrupt)
    );
}

const KEY: [u8; 32] = [7; 32];

#[test]
fn seal_open_round_trip() {
    let sealed = crypto::seal(&KEY, b"{\"version\":1}");
    assert!(sealed.starts_with(b"ELPW\x01"));
    assert!(!sealed.windows(7).any(|w| w == b"version"));
    assert_eq!(&*crypto::open(&KEY, &sealed).unwrap(), b"{\"version\":1}");
    assert_ne!(
        sealed,
        crypto::seal(&KEY, b"{\"version\":1}"),
        "fresh nonce each time"
    );
}

#[test]
fn open_with_wrong_key_fails() {
    let sealed = crypto::seal(&KEY, b"secret");
    assert!(crypto::open(&[8; 32], &sealed).is_err());
}

#[test]
fn open_tampered_byte_fails() {
    let sealed = crypto::seal(&KEY, b"secret");
    for index in 0..sealed.len() {
        let mut tampered = sealed.clone();
        tampered[index] ^= 1;
        assert!(crypto::open(&KEY, &tampered).is_err(), "byte {index}");
    }
    assert!(crypto::open(&KEY, &sealed[..sealed.len() - 1]).is_err());
    assert_eq!(crypto::open(&KEY, b"ELPW"), Err(VaultError::Corrupt));
}

#[test]
fn open_newer_envelope_reports_version() {
    let mut sealed = crypto::seal(&KEY, b"secret");
    sealed[4] = 2;
    assert_eq!(
        crypto::open(&KEY, &sealed),
        Err(VaultError::NewerVersion(2))
    );
}
