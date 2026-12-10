// SPDX-License-Identifier: GPL-3.0-only

//! The set of installed extensions and their lifecycle.
//!
//! Every enable, disable and removal advances the extension's *generation*. Anything that carries
//! work to the engine carries the generation it was planned under, and the engine drops work whose
//! generation is no longer current, so a disabled or removed extension cannot be revived by a
//! request that was already in flight.

use std::collections::BTreeMap;
use std::path::Path;

use elaris_webext_manifest::{ExtensionId, Manifest};

use crate::dynamic_url;
use crate::error::ExtensionError;
use crate::grants::{GrantPolicy, Grants};
use crate::i18n::UiLocale;
use crate::managed;
use crate::package::ExtensionPackage;

/// Identifies one enabled period of one extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(u64);

impl Generation {
    pub fn get(self) -> u64 {
        self.0
    }

    /// The first generation after this one, for a revocation floor: work planned under this
    /// generation is older than it.
    pub fn successor(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Clone, Debug)]
pub struct Extension {
    id: ExtensionId,
    package: ExtensionPackage,
    manifest: Manifest,
    grants: Grants,
    enabled: bool,
    generation: u64,
    /// The host `use_dynamic_url` resources are named by. Minted afresh with every generation and never stored.
    dynamic_host: String,
}

impl Extension {
    pub fn id(&self) -> &ExtensionId {
        &self.id
    }

    pub fn package(&self) -> &ExtensionPackage {
        &self.package
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Whether this was loaded from the developer's own mutable directory, and so has no
    /// integrity guarantee, rather than installed as a managed copy.
    pub fn is_development(&self) -> bool {
        self.package.is_development()
    }

    pub fn generation(&self) -> Generation {
        Generation(self.generation)
    }

    /// The per-session host standing for this extension in the URLs of `use_dynamic_url` resources. It is not the
    /// extension's identity and changes whenever its generation does.
    pub fn dynamic_host(&self) -> &str {
        &self.dynamic_host
    }

    fn renew(&mut self, generation: u64) {
        self.generation = generation;
        self.dynamic_host = dynamic_url::mint();
    }
}

#[derive(Debug, Default)]
pub struct Registry {
    extensions: BTreeMap<ExtensionId, Extension>,
    /// The next generation to hand out, kept across removals so a reinstalled extension never reuses
    /// a number that stale work might still carry.
    next_generation: u64,
    /// For an extension restored at a different version than the one last saved, the version it was.
    /// Taken once, by whoever tells the extension it was updated.
    previous_versions: BTreeMap<ExtensionId, String>,
    /// The language extension manifests and `chrome.i18n` are localised for. Fixed when the registry is made, so a
    /// change of language takes effect at the next start of the browser.
    ui_locale: UiLocale,
}

impl Registry {
    /// An empty registry that localises for `ui_locale`.
    pub fn new(ui_locale: UiLocale) -> Self {
        Self {
            ui_locale,
            ..Self::default()
        }
    }

    pub fn ui_locale(&self) -> &UiLocale {
        &self.ui_locale
    }

    /// Loads an unpacked extension. It starts disabled, because loading is not consent to run.
    pub fn install_unpacked(
        &mut self,
        directory: &Path,
        policy: GrantPolicy,
    ) -> Result<ExtensionId, ExtensionError> {
        let package = ExtensionPackage::open(directory)?;
        let manifest = package.manifest_localised(&self.ui_locale)?;
        let id = identify(&package, &manifest)?;
        let grants = Grants::for_manifest(&manifest, policy);
        self.insert(id, package, manifest, grants, false)
    }

    /// Installs a package into browser-managed storage under `store` and loads that copy. The
    /// manifest must carry a `key`: without one the ID would come from the source path, which a
    /// managed copy no longer has. It starts disabled, like any install.
    pub fn install_managed(
        &mut self,
        source: &Path,
        store: &Path,
        policy: GrantPolicy,
    ) -> Result<ExtensionId, ExtensionError> {
        let source = ExtensionPackage::open(source)?;
        let manifest = source.manifest_localised(&self.ui_locale)?;
        let id = manifest.key_id()?.ok_or(ExtensionError::ManagedNeedsKey)?;
        if self.extensions.contains_key(&id) {
            return Err(ExtensionError::AlreadyInstalled(id));
        }
        let package = managed::install(&source, store, id.as_str())?;
        let grants = Grants::for_manifest(&manifest, policy);
        self.insert(id, package, manifest, grants, false)
    }

    pub(crate) fn insert(
        &mut self,
        id: ExtensionId,
        package: ExtensionPackage,
        manifest: Manifest,
        grants: Grants,
        enabled: bool,
    ) -> Result<ExtensionId, ExtensionError> {
        if self.extensions.contains_key(&id) {
            return Err(ExtensionError::AlreadyInstalled(id));
        }
        let generation = self.allocate_generation();
        self.extensions.insert(
            id.clone(),
            Extension {
                id: id.clone(),
                package,
                manifest,
                grants,
                enabled,
                generation,
                dynamic_host: dynamic_url::mint(),
            },
        );
        Ok(id)
    }

    /// Enables or disables an extension and returns the generation that is now current. Disabling
    /// always advances it; enabling an already enabled extension changes nothing.
    pub fn set_enabled(
        &mut self,
        id: &ExtensionId,
        enabled: bool,
    ) -> Result<Generation, ExtensionError> {
        let extension = self
            .extensions
            .get(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.clone()))?;
        if extension.enabled == enabled {
            return Ok(extension.generation());
        }
        let generation = self.allocate_generation();
        let extension = self.extensions.get_mut(id).expect("checked above");
        extension.enabled = enabled;
        extension.renew(generation);
        Ok(extension.generation())
    }

    /// Allows or withdraws access in private windows. Withdrawing it advances the generation and
    /// returns the new one: work planned while access was allowed must not run any more.
    pub fn set_private_browsing(
        &mut self,
        id: &ExtensionId,
        allowed: bool,
    ) -> Result<Option<Generation>, ExtensionError> {
        self.change_grant(id, |grants| {
            let withdrawn = grants.allows_private_browsing() && !allowed;
            grants.set_private_browsing(allowed);
            withdrawn
        })
    }

    /// Allows or withdraws access to `file:` pages, with the same revocation as private windows.
    pub fn set_file_access(
        &mut self,
        id: &ExtensionId,
        allowed: bool,
    ) -> Result<Option<Generation>, ExtensionError> {
        self.change_grant(id, |grants| {
            let withdrawn = grants.allows_file_access() && !allowed;
            grants.set_file_access(allowed);
            withdrawn
        })
    }

    /// Applies a change to the grants. When it took something away (`change` returns true) the
    /// generation advances and is returned, so the caller can revoke what ran under the old one.
    fn change_grant(
        &mut self,
        id: &ExtensionId,
        change: impl FnOnce(&mut Grants) -> bool,
    ) -> Result<Option<Generation>, ExtensionError> {
        let extension = self
            .extensions
            .get_mut(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.clone()))?;
        if !change(&mut extension.grants) {
            return Ok(None);
        }
        let generation = self.allocate_generation();
        let extension = self.extensions.get_mut(id).expect("checked above");
        extension.renew(generation);
        Ok(Some(extension.generation()))
    }

    /// Removes an extension. Returns it so the caller can tell the engine what to forget.
    pub fn uninstall(&mut self, id: &ExtensionId) -> Result<Extension, ExtensionError> {
        // A reinstall of the same directory is a new install, not an update from what was removed.
        self.previous_versions.remove(id);
        self.extensions
            .remove(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.clone()))
    }

    /// The version an extension had when the profile was last saved, if it was restored at another one. Returns it
    /// once: that is how the extension is told, with `runtime.onInstalled`, that it was updated.
    pub fn take_previous_version(&mut self, id: &ExtensionId) -> Option<String> {
        self.previous_versions.remove(id)
    }

    pub(crate) fn note_previous_version(&mut self, id: ExtensionId, version: String) {
        self.previous_versions.insert(id, version);
    }

    pub fn get(&self, id: &ExtensionId) -> Option<&Extension> {
        self.extensions.get(id)
    }

    /// The enabled extension a dynamic host currently stands for. A host from an earlier generation, another session
    /// or a disabled or removed extension stands for nothing.
    pub fn find_by_dynamic_host(&self, host: &str) -> Option<&Extension> {
        if !dynamic_url::is_well_formed(host) {
            return None;
        }
        self.enabled()
            .find(|extension| extension.dynamic_host == host)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Extension> {
        self.extensions.values()
    }

    pub fn enabled(&self) -> impl Iterator<Item = &Extension> {
        self.iter().filter(|extension| extension.enabled)
    }

    /// Whether work planned under `generation` may still run: the extension exists, is enabled, and
    /// has not been toggled since.
    pub fn is_current(&self, id: &ExtensionId, generation: Generation) -> bool {
        self.get(id)
            .is_some_and(|extension| extension.enabled && extension.generation == generation.0)
    }

    fn allocate_generation(&mut self) -> u64 {
        self.next_generation += 1;
        self.next_generation
    }
}

/// An extension's ID: the one its `key` fixes, or else one derived from where it lives.
pub(crate) fn identify(
    package: &ExtensionPackage,
    manifest: &Manifest,
) -> Result<ExtensionId, ExtensionError> {
    if let Some(id) = manifest.key_id()? {
        return Ok(id);
    }
    Ok(ExtensionId::from_unpacked_path(
        package.root().as_os_str().as_encoded_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    pub(crate) fn extension_dir(manifest_extra: &str) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            format!(r#"{{"manifest_version":3,"name":"t","version":"1"{manifest_extra}}}"#),
        )
        .unwrap();
        directory
    }

    #[test]
    fn withdrawing_private_access_advances_the_generation_and_granting_does_not() {
        let directory = extension_dir("");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        let before = registry.get(&id).unwrap().generation();

        assert_eq!(registry.set_private_browsing(&id, true).unwrap(), None);
        assert_eq!(registry.get(&id).unwrap().generation(), before);

        let floor = registry.set_private_browsing(&id, false).unwrap();
        assert!(floor.is_some_and(|floor| floor.get() > before.get()));
        assert_eq!(registry.get(&id).unwrap().generation(), floor.unwrap());
        assert_eq!(registry.set_private_browsing(&id, false).unwrap(), None);
    }

    #[test]
    fn withdrawing_file_access_revokes_and_granting_does_not() {
        let directory = extension_dir("");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        assert_eq!(registry.set_file_access(&id, true).unwrap(), None);
        assert!(registry.set_file_access(&id, false).unwrap().is_some());
        assert_eq!(registry.set_file_access(&id, false).unwrap(), None);
    }

    #[test]
    fn a_managed_install_needs_a_key_and_is_not_a_development_install() {
        let directory = extension_dir("");
        let store = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        assert!(matches!(
            registry.install_managed(directory.path(), store.path(), GrantPolicy::Nothing),
            Err(ExtensionError::ManagedNeedsKey)
        ));

        let key = "AQIDBA==";
        let keyed = extension_dir(&format!(r#","key":"{key}""#));
        let id = registry
            .install_managed(keyed.path(), store.path(), GrantPolicy::Nothing)
            .unwrap();
        assert!(!registry.get(&id).unwrap().is_development());
        assert!(
            registry
                .get(&id)
                .unwrap()
                .package()
                .root()
                .starts_with(store.path().canonicalize().unwrap())
        );

        let other = extension_dir("");
        let dev = registry
            .install_unpacked(other.path(), GrantPolicy::Nothing)
            .unwrap();
        assert!(registry.get(&dev).unwrap().is_development());
    }

    #[test]
    fn install_starts_disabled_with_a_stable_path_derived_id() {
        let directory = extension_dir("");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        assert!(!registry.get(&id).unwrap().is_enabled());

        let mut again = Registry::default();
        assert_eq!(
            again
                .install_unpacked(directory.path(), GrantPolicy::Nothing)
                .unwrap(),
            id
        );
    }

    #[test]
    fn a_manifest_key_fixes_the_id_wherever_the_directory_is() {
        let first = extension_dir(r#","key":"AQIDBA==""#);
        let second = extension_dir(r#","key":"AQIDBA==""#);
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(first.path(), GrantPolicy::Nothing)
            .unwrap();
        assert_eq!(id, ExtensionId::from_public_key(&[1, 2, 3, 4]));
        assert!(matches!(
            registry.install_unpacked(second.path(), GrantPolicy::Nothing),
            Err(ExtensionError::AlreadyInstalled(_))
        ));
    }

    #[test]
    fn enabling_and_disabling_advance_the_generation() {
        let directory = extension_dir("");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();

        let enabled = registry.set_enabled(&id, true).unwrap();
        assert!(registry.is_current(&id, enabled));
        assert_eq!(registry.set_enabled(&id, true).unwrap(), enabled);

        let disabled = registry.set_enabled(&id, false).unwrap();
        assert_ne!(disabled, enabled);
        assert!(!registry.is_current(&id, enabled));
        assert!(!registry.is_current(&id, disabled));

        let re_enabled = registry.set_enabled(&id, true).unwrap();
        assert!(re_enabled.get() > disabled.get());
        assert!(!registry.is_current(&id, enabled));
        assert!(registry.is_current(&id, re_enabled));
    }

    #[test]
    fn removed_extensions_are_never_current_and_generations_are_not_reused() {
        let directory = extension_dir("");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        let generation = registry.set_enabled(&id, true).unwrap();
        registry.uninstall(&id).unwrap();
        assert!(!registry.is_current(&id, generation));
        assert!(matches!(
            registry.uninstall(&id),
            Err(ExtensionError::NotInstalled(_))
        ));
        assert!(matches!(
            registry.set_enabled(&id, true),
            Err(ExtensionError::NotInstalled(_))
        ));

        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        let reinstalled = registry.set_enabled(&id, true).unwrap();
        assert!(reinstalled.get() > generation.get());
        assert!(!registry.is_current(&id, generation));
    }

    #[test]
    fn a_bad_manifest_installs_nothing() {
        let directory = extension_dir(r#","permissions":["notAPermission"]"#);
        let mut registry = Registry::default();
        assert!(
            registry
                .install_unpacked(directory.path(), GrantPolicy::Requested)
                .is_err()
        );
        assert_eq!(registry.iter().count(), 0);
    }
}
