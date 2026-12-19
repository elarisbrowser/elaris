// SPDX-License-Identifier: GPL-3.0-only

use super::{Login, SaveOffer, SealedSecret, Secret, Vault, VaultError, crypto};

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
    let offer = Vault::default().decide(ORIGIN, "ann", &secret("p"), None);
    assert_eq!(offer, SaveOffer::Save);
}

#[test]
fn decide_identical_login_offers_nothing() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("p"), None),
        SaveOffer::Nothing
    );
}

#[test]
fn decide_changed_password_offers_update() {
    let (vault, id) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("q"), None),
        SaveOffer::Update { id }
    );
}

#[test]
fn decide_new_username_offers_save() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "bob", &secret("p"), None),
        SaveOffer::Save
    );
}

#[test]
fn decide_empty_password_offers_nothing() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret(""), None),
        SaveOffer::Nothing
    );
    assert_eq!(
        Vault::default().decide(ORIGIN, "ann", &secret(""), None),
        SaveOffer::Nothing
    );
}

#[test]
fn decide_never_site_offers_nothing() {
    let mut vault = Vault::default();
    vault.never(ORIGIN);
    assert_eq!(
        vault.decide(ORIGIN, "ann", &secret("p"), None),
        SaveOffer::Nothing
    );
    assert_eq!(
        vault.decide("https://b.example", "ann", &secret("p"), None),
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
    assert_eq!(login.password.unseal(), secret("q"));
    assert_eq!((login.created_ms, login.updated_ms), (1, 5));
}

#[test]
fn edit_and_delete_by_id() {
    let (mut vault, id) = vault_with("ann", "p");
    assert!(vault.edit(id, "anna", Some(&secret("q")), 9));
    let login = &vault.logins()[0];
    assert_eq!((login.username.as_str(), login.updated_ms), ("anna", 9));
    assert_eq!(login.password.unseal(), secret("q"));
    assert!(!vault.edit(id + 1, "x", Some(&secret("y")), 9));

    assert!(vault.delete(id));
    assert!(!vault.delete(id));
    assert!(vault.logins().is_empty());
}

#[test]
fn restore_puts_a_deleted_login_back_under_a_new_id() {
    let (mut vault, id) = vault_with("ann", "p");
    vault.edit(id, "ann", Some(&secret("q")), 5);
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
    assert_eq!(vault.logins()[0].password.unseal(), secret("r"));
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
const ID: crypto::VaultId = [3; crypto::VAULT_ID_LEN];

#[test]
fn seal_open_round_trip() {
    let sealed = crypto::seal(&KEY, &ID, b"{\"version\":1}");
    assert!(sealed.starts_with(b"ELPW\x01"));
    assert_eq!(crypto::vault_id(&sealed), Ok(ID));
    assert!(!sealed.windows(7).any(|w| w == b"version"));
    assert_eq!(&*crypto::open(&KEY, &sealed).unwrap(), b"{\"version\":1}");
    assert_ne!(
        sealed,
        crypto::seal(&KEY, &ID, b"{\"version\":1}"),
        "fresh nonce each time"
    );
}

#[test]
fn vault_ids_are_random() {
    assert_ne!(crypto::generate_vault_id(), crypto::generate_vault_id());
}

#[test]
fn open_with_wrong_key_fails() {
    let sealed = crypto::seal(&KEY, &ID, b"secret");
    assert!(crypto::open(&[8; 32], &sealed).is_err());
}

#[test]
fn open_tampered_byte_fails() {
    let sealed = crypto::seal(&KEY, &ID, b"secret");
    for index in 0..sealed.len() {
        let mut tampered = sealed.clone();
        tampered[index] ^= 1;
        assert!(crypto::open(&KEY, &tampered).is_err(), "byte {index}");
    }
    assert!(crypto::open(&KEY, &sealed[..sealed.len() - 1]).is_err());
    assert_eq!(crypto::open(&KEY, b"ELPW"), Err(VaultError::Corrupt));
    assert_eq!(crypto::vault_id(b"ELPW"), Err(VaultError::Corrupt));
}

#[test]
fn open_newer_envelope_reports_version() {
    let mut sealed = crypto::seal(&KEY, &ID, b"secret");
    sealed[4] = 2;
    assert_eq!(
        crypto::open(&KEY, &sealed),
        Err(VaultError::NewerVersion(2))
    );
    assert_eq!(crypto::vault_id(&sealed), Err(VaultError::NewerVersion(2)));
}

#[test]
fn sealed_secret_round_trips_and_is_redacted() {
    let sealed = SealedSecret::new(&secret("hunter2"));
    assert_eq!(sealed.unseal(), secret("hunter2"));
    assert!(sealed.matches(&secret("hunter2")));
    assert!(!sealed.matches(&secret("hunter3")));
    assert!(!sealed.is_empty());
    assert!(SealedSecret::new(&secret("")).is_empty());
    assert_eq!(format!("{sealed:?}"), "Secret([redacted])");
    assert_eq!(sealed, SealedSecret::new(&secret("hunter2")));
}

#[test]
fn passwords_are_hex_in_the_file_and_never_plain() {
    let (vault, _) = vault_with("ann", "hunter\"2\u{e9}");
    let encoded = vault.encode();
    let text = std::str::from_utf8(&encoded).unwrap();
    assert!(!text.contains("hunter"), "{text}");
    assert!(
        text.contains("\"68756e746572223 2c3a9\"".replace(' ', "").as_str()),
        "{text}"
    );
    let decoded = Vault::decode(&encoded).unwrap();
    assert_eq!(
        decoded.logins()[0].password.unseal(),
        secret("hunter\"2\u{e9}")
    );
}

#[test]
fn decode_refuses_a_password_that_isnt_hex() {
    let bytes = br#"{"version":1,"logins":[{"id":1,"origin":"https://a.example","username":"ann","password":"plain","created_ms":1,"updated_ms":1}],"never":[],"next_id":2}"#;
    assert_eq!(Vault::decode(bytes), Err(VaultError::Corrupt));
}

#[test]
fn decode_never_hands_out_an_id_in_use() {
    let bytes = br#"{"version":1,"logins":[{"id":7,"origin":"https://a.example","username":"ann","password":"70","created_ms":1,"updated_ms":1}],"never":[],"next_id":2}"#;
    let mut vault = Vault::decode(bytes).unwrap();
    assert_eq!(vault.save(ORIGIN, "bob", secret("q"), 2), 8);
}

#[test]
fn decide_without_username_updates_the_login_the_current_password_names() {
    let mut vault = Vault::default();
    vault.save(ORIGIN, "ann", secret("old"), 1);
    let bob = vault.save(ORIGIN, "bob", secret("bobs"), 1);
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("new"), Some(&secret("bobs"))),
        SaveOffer::Update { id: bob }
    );
    // Without a current password that names one, two logins leave nothing to update.
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("new"), Some(&secret("other"))),
        SaveOffer::Save
    );
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("new"), None),
        SaveOffer::Save
    );
}

#[test]
fn decide_without_username_updates_the_sites_only_login() {
    let (vault, id) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("q"), Some(&secret("typo"))),
        SaveOffer::Update { id }
    );
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("q"), None),
        SaveOffer::Save
    );
}

#[test]
fn decide_without_username_offers_nothing_for_a_saved_password() {
    let (vault, _) = vault_with("ann", "p");
    assert_eq!(
        vault.decide(ORIGIN, "", &secret("p"), None),
        SaveOffer::Nothing
    );
}

#[test]
fn accept_updates_the_matched_login_and_keeps_its_username() {
    let (mut vault, id) = vault_with("ann", "old");
    let accepted = vault.accept(ORIGIN, "", secret("new"), Some(&secret("old")), 4);
    assert_eq!(accepted, Some(id));
    assert_eq!(vault.logins().len(), 1);
    assert_eq!(vault.logins()[0].username, "ann");
    assert_eq!(vault.logins()[0].password.unseal(), secret("new"));
    assert_eq!(vault.accept(ORIGIN, "ann", secret("new"), None, 5), None);
    assert_eq!(
        vault.accept(ORIGIN, "bob", secret("b"), None, 6),
        Some(id + 1)
    );
}

#[test]
fn clears_count_generations_and_keep_ids_unused() {
    let (mut vault, id) = vault_with("ann", "p");
    let generation = vault.generation();
    vault.clear();
    assert_eq!(vault.generation(), generation + 1);
    let cleared = vault.cleared();
    assert_eq!(cleared.generation(), generation + 2);
    let mut cleared = cleared;
    assert!(cleared.save(ORIGIN, "ann", secret("p"), 2) > id);
}
