// SPDX-License-Identifier: GPL-3.0-only

//! Whether a package with broken localisation installs, compared with what Chromium 159 did with the same packages
//! (`tools/extension-compat/i18n_load_probe.py`, recorded in `i18n-probe/chromium-159-load.json`). Only accept or
//! refuse is compared; the error texts are Chromium's and Elaris's own.
//!
//! `installs_the_real_bitwarden_package` runs when `ELARIS_BITWARDEN_PACKAGE` names the unpacked
//! `oss-dist-chrome-2026.11.0` directory, which is too large to keep in the repository.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use elaris_extensions::{GrantPolicy, Registry, UiLocale};
use serde_json::{Value, json};

const EN: &str = r#"{"hello":{"message":"Hello"},"extName":{"message":"Probe"}}"#;

fn en_gb() -> UiLocale {
    UiLocale::new("en-GB", &["en-GB", "en-US", "en"])
}

struct Variant {
    manifest: Value,
    files: Vec<(String, String)>,
}

fn catalog(locale: &str, text: &str) -> (String, String) {
    (format!("_locales/{locale}/messages.json"), text.to_owned())
}

fn english_plus(extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut files = vec![catalog("en", EN)];
    files.extend(extra.iter().map(|(locale, text)| catalog(locale, text)));
    files
}

fn en_with(entry: Value) -> Vec<(String, String)> {
    let mut messages: Value = serde_json::from_str(EN).unwrap();
    messages
        .as_object_mut()
        .unwrap()
        .insert("bad".into(), entry);
    vec![catalog("en", &messages.to_string())]
}

fn variants() -> BTreeMap<&'static str, Variant> {
    let base = json!({
        "manifest_version": 3, "name": "__MSG_extName__", "version": "1.0", "default_locale": "en",
        "background": { "service_worker": "worker.js" }
    });
    let with = |changes: Value| {
        let mut manifest = base.clone();
        for (key, value) in changes.as_object().unwrap() {
            manifest[key] = value.clone();
        }
        manifest
    };
    let without_default = {
        let mut manifest = base.clone();
        manifest["name"] = json!("plain");
        manifest.as_object_mut().unwrap().remove("default_locale");
        manifest
    };
    let mut all = BTreeMap::new();
    let mut add = |name, manifest: Value, files: Vec<(String, String)>| {
        all.insert(name, Variant { manifest, files });
    };
    add("baseline", base.clone(), english_plus(&[]));
    add(
        "no_default_locale_but_locales_dir",
        without_default,
        english_plus(&[]),
    );
    add(
        "default_locale_dir_absent",
        with(json!({"default_locale": "de"})),
        english_plus(&[]),
    );
    add(
        "default_locale_without_locales_dir",
        with(json!({"name": "plain"})),
        vec![],
    );
    add(
        "default_locale_hyphenated",
        with(json!({"default_locale": "en-US"})),
        vec![catalog("en_US", EN)],
    );
    add(
        "default_locale_not_a_locale",
        with(json!({"default_locale": "not a locale"})),
        vec![catalog("not a locale", EN)],
    );
    add(
        "default_catalog_malformed",
        base.clone(),
        vec![catalog("en", "{ not json")],
    );
    add(
        "default_catalog_top_level_array",
        base.clone(),
        vec![catalog("en", "[]")],
    );
    add(
        "default_catalog_empty_object",
        with(json!({"name": "plain"})),
        vec![catalog("en", "{}")],
    );
    add(
        "default_catalog_file_absent",
        base.clone(),
        vec![("_locales/en/other.txt".into(), "x".into())],
    );
    add(
        "other_catalog_malformed",
        base.clone(),
        english_plus(&[("fr", "{ not json")]),
    );
    add(
        "other_catalog_file_absent",
        base.clone(),
        vec![
            catalog("en", EN),
            ("_locales/fr/other.txt".into(), "x".into()),
        ],
    );
    add(
        "other_locale_dir_invalid_name",
        base.clone(),
        english_plus(&[("not a locale", EN)]),
    );
    add(
        "other_locale_dir_hyphenated",
        base.clone(),
        english_plus(&[("en-US", EN)]),
    );
    add(
        "manifest_message_undefined",
        with(json!({"name": "__MSG_nope__"})),
        english_plus(&[]),
    );
    add(
        "manifest_message_name_case",
        with(json!({"name": "__MSG_EXTNAME__"})),
        english_plus(&[]),
    );
    add(
        "manifest_message_predefined",
        with(json!({"name": "__MSG_@@extension_id__"})),
        english_plus(&[]),
    );
    add(
        "manifest_message_only_in_other_locale",
        with(json!({"name": "__MSG_frOnly__"})),
        english_plus(&[("fr", r#"{"frOnly":{"message":"x"}}"#)]),
    );
    add(
        "manifest_message_inside_text",
        with(json!({"name": "a __MSG_hello__ b"})),
        english_plus(&[]),
    );
    add(
        "manifest_message_in_version",
        with(json!({"version": "__MSG_hello__"})),
        english_plus(&[]),
    );
    add(
        "message_without_message_field",
        base.clone(),
        en_with(json!({})),
    );
    add(
        "message_not_a_string",
        base.clone(),
        en_with(json!({"message": 5})),
    );
    let named = |name: &str| {
        let mut messages: Value = serde_json::from_str(EN).unwrap();
        messages[name] = json!({"message": "x"});
        vec![catalog("en", &messages.to_string())]
    };
    add("message_name_with_space", base.clone(), named("a b"));
    add("message_name_non_ascii", base.clone(), named("é"));
    add(
        "message_names_differing_by_case",
        base.clone(),
        named("Hello"),
    );
    add(
        "undefined_placeholder",
        base.clone(),
        en_with(json!({"message": "[$nothere$]"})),
    );
    add(
        "placeholder_without_content",
        base.clone(),
        en_with(json!({"message": "$x$", "placeholders": {"x": {}}})),
    );
    add(
        "placeholders_differing_by_case",
        base.clone(),
        en_with(
            json!({"message": "$a$", "placeholders": {"a": {"content": "1"}, "A": {"content": "2"}}}),
        ),
    );
    add(
        "placeholder_name_with_space",
        base.clone(),
        en_with(json!({"message": "x", "placeholders": {"a b": {"content": "1"}}})),
    );
    add(
        "dollar_name_undefined_digits",
        base.clone(),
        en_with(json!({"message": "$1$2"})),
    );
    add(
        "lone_dollars_fine",
        base,
        en_with(json!({"message": "5$ and $x and $$ and $ "})),
    );
    all
}

fn install(variant: &Variant) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("manifest.json"),
        variant.manifest.to_string(),
    )
    .unwrap();
    std::fs::write(dir.path().join("worker.js"), "").unwrap();
    for (path, content) in &variant.files {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content).unwrap();
    }
    Registry::new(en_gb())
        .install_unpacked(dir.path(), GrantPolicy::Nothing)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[test]
fn packages_with_broken_localisation_install_exactly_when_chromium_loads_them() {
    let baseline = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/extension-compat/i18n-probe/chromium-159-load.json");
    let baseline: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(baseline).unwrap()).unwrap();
    let variants = variants();
    // Every recorded case is compared, and every compared case was recorded.
    assert_eq!(
        baseline.keys().map(String::as_str).collect::<Vec<_>>(),
        variants.keys().copied().collect::<Vec<_>>()
    );
    let mut differences = Vec::new();
    for (name, variant) in &variants {
        let chromium_loaded = baseline[*name].starts_with("loaded");
        let result = install(variant);
        if result.is_ok() != chromium_loaded {
            differences.push(format!(
                "{name}: Chromium {}, Elaris {result:?}",
                if chromium_loaded {
                    "loaded it"
                } else {
                    "refused it"
                }
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_localised_name_reaches_the_extension() {
    let variant = &variants()["baseline"];
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("manifest.json"),
        variant.manifest.to_string(),
    )
    .unwrap();
    std::fs::write(dir.path().join("worker.js"), "").unwrap();
    for (path, content) in &variant.files {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content).unwrap();
    }
    let mut registry = Registry::new(en_gb());
    let id = registry
        .install_unpacked(dir.path(), GrantPolicy::Nothing)
        .unwrap();
    let extension = registry.get(&id).unwrap();
    assert_eq!(extension.manifest().name, "Probe");
    let json: Value = serde_json::from_str(
        &extension
            .package()
            .manifest_json_localised(&en_gb())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(json["name"], "Probe");
    // `getManifest` keeps the keys the extension wrote.
    assert_eq!(json["default_locale"], "en");
}

fn bitwarden_package() -> Option<PathBuf> {
    std::env::var_os("ELARIS_BITWARDEN_PACKAGE").map(PathBuf::from)
}

#[test]
fn installs_the_real_bitwarden_package() {
    let Some(directory) = bitwarden_package() else {
        eprintln!("ELARIS_BITWARDEN_PACKAGE is not set; skipping");
        return;
    };
    let mut registry = Registry::new(UiLocale::new("en-US", &["en-US", "en"]));
    let id = registry
        .install_unpacked(&directory, GrantPolicy::Requested)
        .expect("Bitwarden's unmodified package should install");
    assert_eq!(
        registry.get(&id).unwrap().manifest().name,
        "Bitwarden Password Manager"
    );
    registry.set_enabled(&id, true).unwrap();
    let extension = registry.get(&id).unwrap();
    // Nothing of the package was changed to get here.
    assert!(directory.join("popup/index.html").is_file());
    // Dynamic URLs: the overlay is named by the per-session host, the popup by the ID.
    assert!(
        registry
            .resource_url(&id, "overlay/menu.html")
            .unwrap()
            .contains(extension.dynamic_host())
    );
    assert!(
        registry
            .resource_url(&id, "popup/index.html")
            .unwrap()
            .contains(id.as_str())
    );
}
