// SPDX-License-Identifier: GPL-3.0-only

//! What the engine holds for an extension so that its contexts can answer, without a round trip to the browser, the
//! calls that only need data the browser already decided:
//!
//! * `runtime.getURL`: the per-session host of `use_dynamic_url` resources and the patterns that name them
//!   ([`crate::dynamic_url`]). The engine only *names* a URL from this; whether a request for it is served is decided
//!   here, in the browser process, by [`crate::resources`].
//! * `chrome.i18n`: the resolved catalog ([`crate::i18n`]), the UI language and the accept languages.
//!
//! It is plain JSON and is sent again whenever the extension's generation changes. It is not stored, and nothing in it
//! is the extension's identity.

use serde_json::json;

use crate::error::ExtensionError;
use crate::i18n::UiLocale;
use crate::registry::Extension;

/// The most the engine accepts (`maximum_environment_bytes` in `bridge.cpp`). Checked here so that an oversize
/// package is refused by name rather than failing the registration after the fact.
pub const MAXIMUM_BYTES: usize = 32 * 1024 * 1024;

/// The environment of `extension`, as JSON.
pub fn json(extension: &Extension, ui: &UiLocale) -> Result<String, ExtensionError> {
    let id = extension.id().as_str();
    let messages = match extension.package().catalogs(ui)? {
        Some(catalogs) => catalogs.with_extension_id(id).for_engine(),
        None => crate::i18n::Catalogs::for_engine_without_catalogs(id, ui),
    };
    let text = json!({
        "dynamic": {
            "host": extension.dynamic_host(),
            "patterns": extension.manifest().web_accessible_resources.dynamic_patterns(),
        },
        "i18n": {
            "ui_language": ui.ui_language(),
            "accept_languages": ui.accept_languages(),
            "messages": messages,
        },
    })
    .to_string();
    if text.len() > MAXIMUM_BYTES {
        return Err(crate::i18n::I18nError::TooLarge.into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::grants::GrantPolicy;
    use crate::registry::Registry;

    fn installed(manifest: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Registry) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manifest.json"), manifest).unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut registry = Registry::new(UiLocale::new("en-GB", &["en-GB", "en"]));
        let id = registry
            .install_unpacked(dir.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        (dir, registry)
    }

    fn environment(registry: &Registry) -> Value {
        let extension = registry.iter().next().unwrap();
        serde_json::from_str(&json(extension, registry.ui_locale()).unwrap()).unwrap()
    }

    #[test]
    fn carries_the_dynamic_host_patterns_and_the_catalog() {
        let (_dir, registry) = installed(
            r#"{"manifest_version":3,"name":"__MSG_n__","version":"1","default_locale":"en",
                "web_accessible_resources":[{"resources":["dyn/*"],"matches":["<all_urls>"],"use_dynamic_url":true},
                                            {"resources":["x.js"],"matches":["<all_urls>"]}]}"#,
            &[(
                "_locales/en/messages.json",
                r#"{"n":{"message":"Name"},"Hi":{"message":"Hello $1"}}"#,
            )],
        );
        let environment = environment(&registry);
        let extension = registry.iter().next().unwrap();
        assert_eq!(environment["dynamic"]["host"], extension.dynamic_host());
        assert_eq!(
            environment["dynamic"]["patterns"],
            serde_json::json!(["dyn/*"])
        );
        assert_eq!(environment["i18n"]["ui_language"], "en-GB");
        assert_eq!(
            environment["i18n"]["accept_languages"],
            serde_json::json!(["en-GB", "en"])
        );
        let messages = &environment["i18n"]["messages"];
        assert_eq!(messages["hi"], "Hello $1");
        assert_eq!(messages["@@ui_locale"], "en_GB");
        assert_eq!(messages["@@extension_id"], extension.id().as_str());
        assert_eq!(messages["@@bidi_dir"], "ltr");
    }

    #[test]
    fn a_package_that_does_not_localise_still_has_the_predefined_messages() {
        let (_dir, registry) = installed(r#"{"manifest_version":3,"name":"T","version":"1"}"#, &[]);
        let environment = environment(&registry);
        assert_eq!(environment["dynamic"]["patterns"], serde_json::json!([]));
        assert_eq!(environment["i18n"]["messages"]["@@ui_locale"], "en_GB");
        assert!(environment["i18n"]["messages"].get("hello").is_none());
    }

    #[test]
    fn the_host_changes_with_the_generation_so_the_engine_is_told_again() {
        let (_dir, mut registry) =
            installed(r#"{"manifest_version":3,"name":"T","version":"1"}"#, &[]);
        let before = environment(&registry)["dynamic"]["host"].clone();
        let id = registry.iter().next().unwrap().id().clone();
        registry.set_enabled(&id, false).unwrap();
        registry.set_enabled(&id, true).unwrap();
        assert_ne!(environment(&registry)["dynamic"]["host"], before);
    }
}
