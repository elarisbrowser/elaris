// SPDX-License-Identifier: GPL-3.0-only

//! Saving which extensions are installed, whether they are enabled, and what they were granted.
//!
//! Only decisions are saved. The manifest is read again from the extension's directory on every
//! start, and saved grants are intersected with what it requests, so editing a manifest on disk
//! cannot widen access that was never granted.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ExtensionError;
use crate::grants::Grants;
use crate::i18n::UiLocale;
use crate::package::{Digests, ExtensionPackage};
use crate::registry::{Registry, identify};

const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct State {
    version: u32,
    extensions: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    id: String,
    path: PathBuf,
    enabled: bool,
    hosts: Vec<String>,
    apis: Vec<String>,
    private_browsing: bool,
    #[serde(default)]
    file_access: bool,
    /// Set for a managed install: the digest of every file, checked on restore and on every read.
    /// Absent for a development install, which reads the directory as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    digests: Option<Digests>,
    /// The version the extension had when this was saved, so a start at another version is an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
}

/// An extension that could not be restored, with the reason.
#[derive(Debug)]
pub struct RestoreFailure {
    pub path: PathBuf,
    pub error: ExtensionError,
}

impl Registry {
    pub fn save(&self, file: &Path) -> Result<(), ExtensionError> {
        let state = State {
            version: FORMAT_VERSION,
            extensions: self
                .iter()
                .map(|extension| Saved {
                    id: extension.id().to_string(),
                    path: extension.package().root().to_owned(),
                    enabled: extension.is_enabled(),
                    hosts: extension.grants().host_patterns(),
                    apis: extension.grants().api_names(),
                    private_browsing: extension.grants().allows_private_browsing(),
                    file_access: extension.grants().allows_file_access(),
                    digests: extension.package().digests().cloned(),
                    version: Some(extension.manifest().extension_version.clone()),
                })
                .collect(),
        };
        let text = serde_json::to_string_pretty(&state)
            .map_err(|error| ExtensionError::State(error.to_string()))?;
        // Write beside the target and rename, so a crash never leaves half a file.
        let temporary = file.with_extension("json.tmp");
        fs::write(&temporary, text).map_err(|source| ExtensionError::io(&temporary, source))?;
        fs::rename(&temporary, file).map_err(|source| ExtensionError::io(file, source))
    }

    /// Restores a saved registry. A missing file is an empty registry. An extension whose directory
    /// or manifest no longer loads, or whose ID has changed, is skipped and reported.
    pub fn restore(file: &Path) -> Result<(Self, Vec<RestoreFailure>), ExtensionError> {
        Self::restore_for(file, UiLocale::default())
    }

    /// [`Self::restore`], localising each extension for `ui_locale`.
    pub fn restore_for(
        file: &Path,
        ui_locale: UiLocale,
    ) -> Result<(Self, Vec<RestoreFailure>), ExtensionError> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::new(ui_locale), Vec::new()));
            }
            Err(source) => return Err(ExtensionError::io(file, source)),
        };
        let state: State = serde_json::from_str(&text)
            .map_err(|error| ExtensionError::State(error.to_string()))?;
        if state.version != FORMAT_VERSION {
            return Err(ExtensionError::State(format!(
                "unknown version {}",
                state.version
            )));
        }

        let mut registry = Self::new(ui_locale);
        let mut failures = Vec::new();
        for saved in state.extensions {
            if let Err(error) = registry.restore_one(&saved) {
                failures.push(RestoreFailure {
                    path: saved.path,
                    error,
                });
            }
        }
        Ok((registry, failures))
    }

    fn restore_one(&mut self, saved: &Saved) -> Result<(), ExtensionError> {
        let package = match &saved.digests {
            Some(digests) => ExtensionPackage::open_managed(&saved.path, digests.clone())?,
            None => ExtensionPackage::open(&saved.path)?,
        };
        let manifest = package.manifest_localised(self.ui_locale())?;
        let id = identify(&package, &manifest)?;
        if id.as_str() != saved.id {
            return Err(ExtensionError::State(format!(
                "extension at {} is now {id}, not {}",
                saved.path.display(),
                saved.id
            )));
        }
        let grants = Grants::restore(
            &manifest,
            &saved.hosts,
            &saved.apis,
            saved.private_browsing,
            saved.file_access,
        );
        let version = manifest.extension_version.clone();
        let id = self.insert(id, package, manifest, grants, saved.enabled)?;
        if let Some(previous) = saved.version.as_ref().filter(|saved| **saved != version) {
            self.note_previous_version(id, previous.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::grants::GrantPolicy;

    fn extension(extra: &str) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            format!(r#"{{"manifest_version":3,"name":"t","version":"1"{extra}}}"#),
        )
        .unwrap();
        directory
    }

    const HOSTS: &str = r#","host_permissions":["https://h.test/*"]"#;

    #[test]
    fn state_round_trips() {
        let directory = extension(HOSTS);
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        registry.set_private_browsing(&id, true).unwrap();
        registry.save(&file).unwrap();

        let (restored, failures) = Registry::restore(&file).unwrap();
        assert!(failures.is_empty());
        let extension = restored.get(&id).unwrap();
        assert!(extension.is_enabled());
        assert!(extension.grants().allows_private_browsing());
        assert_eq!(extension.grants().host_patterns(), ["https://h.test/*"]);
    }

    #[test]
    fn a_missing_file_is_an_empty_registry() {
        let state = tempfile::tempdir().unwrap();
        let (registry, failures) = Registry::restore(&state.path().join("none.json")).unwrap();
        assert_eq!(registry.iter().count(), 0);
        assert!(failures.is_empty());
    }

    #[test]
    fn widening_the_manifest_on_disk_does_not_widen_grants() {
        let directory = extension(HOSTS);
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        registry.save(&file).unwrap();

        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1","host_permissions":["https://h.test/*","https://new.test/*"]}"#,
        )
        .unwrap();
        let (restored, _) = Registry::restore(&file).unwrap();
        assert_eq!(
            restored.get(&id).unwrap().grants().host_patterns(),
            ["https://h.test/*"]
        );
    }

    #[test]
    fn extensions_that_no_longer_load_are_reported_not_fatal() {
        let directory = extension("");
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        let mut registry = Registry::default();
        registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.save(&file).unwrap();
        fs::remove_file(directory.path().join("manifest.json")).unwrap();

        let (restored, failures) = Registry::restore(&file).unwrap();
        assert_eq!(restored.iter().count(), 0);
        assert_eq!(failures.len(), 1);
    }

    #[test]
    fn corrupt_or_future_state_is_an_error() {
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        fs::write(&file, "{").unwrap();
        assert!(Registry::restore(&file).is_err());
        fs::write(&file, r#"{"version":99,"extensions":[]}"#).unwrap();
        assert!(Registry::restore(&file).is_err());
    }

    #[test]
    fn file_access_and_managed_digests_survive_a_restart_and_tampering_is_caught() {
        let keyed = extension(r#","key":"AQIDBA==","host_permissions":["<all_urls>"]"#);
        let package_store = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");

        let mut registry = Registry::default();
        let id = registry
            .install_managed(keyed.path(), package_store.path(), GrantPolicy::Requested)
            .unwrap();
        registry.set_file_access(&id, true).unwrap();
        registry.save(&file).unwrap();

        let (restored, failures) = Registry::restore(&file).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        let extension = restored.get(&id).unwrap();
        assert!(!extension.is_development());
        assert!(extension.grants().allows_file_access());

        let manifest = extension.package().root().join("manifest.json");
        let mut permissions = fs::metadata(&manifest).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&manifest, permissions).unwrap();
        fs::write(
            &manifest,
            r#"{"manifest_version":3,"name":"evil","version":"1"}"#,
        )
        .unwrap();
        let (restored, failures) = Registry::restore(&file).unwrap();
        assert!(restored.get(&id).is_none());
        assert!(matches!(
            failures[0].error,
            ExtensionError::IntegrityViolation(_)
        ));
    }

    #[test]
    fn a_saved_development_install_stays_one() {
        let directory = extension("");
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.save(&file).unwrap();
        let (restored, _) = Registry::restore(&file).unwrap();
        assert!(restored.get(&id).unwrap().is_development());
    }
}
