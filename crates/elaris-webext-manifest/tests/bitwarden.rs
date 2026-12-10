// SPDX-License-Identifier: GPL-3.0-only

//! Bitwarden's own manifest, unmodified.
//!
//! `fixtures/bitwarden-chrome-2026.11.0.manifest.json` is `manifest.json` from `oss-dist-chrome-2026.11.0.zip`
//! (browser-v2026.11.0 in bitwarden/clients, GPL-3.0), byte for byte; its SHA-256 is checked so that nobody tidies it
//! into passing. It is the compatibility target for `use_dynamic_url`, localised manifest fields and `action`.

use elaris_webext_manifest::{Addressing, Manifest, Requester, ResourcePath};
use sha2::{Digest, Sha256};
use url::Url;

const MANIFEST: &str = include_str!("fixtures/bitwarden-chrome-2026.11.0.manifest.json");
const SHA256: &str = "bf047aa2faf37a252c2bff02d509291d1941779e59b5f5853dd6b2033d833d65";

fn path(text: &str) -> ResourcePath {
    ResourcePath::parse(text).unwrap()
}

#[test]
fn the_fixture_is_the_published_file() {
    let digest: String = Sha256::digest(MANIFEST.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, SHA256);
    assert!(MANIFEST.contains("\"use_dynamic_url\": true"));
}

#[test]
fn the_original_manifest_is_accepted() {
    let manifest = Manifest::parse(MANIFEST).expect("Bitwarden's manifest should load");
    assert_eq!(manifest.extension_version, "2026.11.0");
    assert!(manifest.background.is_some());
    assert_eq!(manifest.content_scripts.len(), 2);
}

#[test]
fn its_resources_are_dynamic_and_reachable_only_the_way_chromium_allows() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let wars = &manifest.web_accessible_resources;
    let site = Url::parse("https://example.com/login").unwrap();
    let web = Requester::Website(&site);
    for file in [
        "overlay/menu.html",
        "notification/bar.html",
        "content/fido2-page-script.js",
        "popup/fonts/Roboto.woff2",
    ] {
        assert!(wars.is_dynamic(&path(file)), "{file} is named dynamically");
        assert!(
            wars.allows(&path(file), &web, Addressing::Dynamic),
            "{file}"
        );
        assert!(
            !wars.allows(&path(file), &web, Addressing::Permanent),
            "{file}"
        );
    }
    // The popup and the worker are the extension's own; a website gets neither.
    for file in ["popup/index.html", "background.js"] {
        assert!(!wars.is_dynamic(&path(file)));
        assert!(
            !wars.allows(&path(file), &web, Addressing::Dynamic),
            "{file}"
        );
        assert!(
            !wars.allows(&path(file), &web, Addressing::Permanent),
            "{file}"
        );
        assert!(wars.allows(&path(file), &Requester::Own, Addressing::Permanent));
    }
}
