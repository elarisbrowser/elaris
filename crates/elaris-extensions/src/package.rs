// SPDX-License-Identifier: GPL-3.0-only

//! An unpacked extension directory, and the only code that reads files from it.
//!
//! Every read goes through [`ExtensionPackage::read`], which resolves symlinks and then insists the
//! result is a regular file under the extension's own canonical root. A manifest path that is
//! syntactically clean can still escape through a symlink; this is the check that stops it.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use elaris_webext_manifest::{Manifest, ResourcePath};
use sha2::{Digest, Sha256};

use crate::error::ExtensionError;
use crate::i18n::{Catalogs, I18nError, LOCALES_DIR, LocaleSource, MESSAGES_FILE, UiLocale};

const MANIFEST_FILE: &str = "manifest.json";

/// Larger files are refused: a content script is source text, and a package that needs more is not
/// one this runtime should read into memory.
pub const MAX_RESOURCE_BYTES: u64 = 8 * 1024 * 1024;

/// SHA-256 of every file of a managed package, as lowercase hex, by path relative to the root.
pub type Digests = BTreeMap<String, String>;

/// A package is either a *development* one, a directory the developer keeps editing and which is
/// read as it is, or a *managed* one, a private copy whose every read is checked against the
/// digests taken when it was installed. Only the second gives integrity; see [`crate::managed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPackage {
    root: PathBuf,
    digests: Option<Digests>,
}

impl ExtensionPackage {
    /// Opens a directory that holds a `manifest.json`. The root is canonicalised once here, so every
    /// later containment check compares against a path with no symlinks in it.
    pub fn open(directory: &Path) -> Result<Self, ExtensionError> {
        let root = directory
            .canonicalize()
            .map_err(|source| ExtensionError::io(directory, source))?;
        if !root.is_dir() {
            return Err(ExtensionError::NotAnExtensionDirectory(
                root,
                "not a directory",
            ));
        }
        let package = Self {
            root,
            digests: None,
        };
        package.read_within_root(MANIFEST_FILE)?;
        Ok(package)
    }

    /// Opens a package copied into browser-managed storage. Every file is read and checked against
    /// `digests` now, and again on every later read, so a file changed since install is refused.
    pub fn open_managed(directory: &Path, digests: Digests) -> Result<Self, ExtensionError> {
        let root = directory
            .canonicalize()
            .map_err(|source| ExtensionError::io(directory, source))?;
        let package = Self {
            root,
            digests: Some(digests),
        };
        for name in package.digests.iter().flat_map(BTreeMap::keys) {
            package.read_within_root(name)?;
        }
        package.read_within_root(MANIFEST_FILE)?;
        Ok(package)
    }

    /// Whether this is a developer's own mutable directory rather than a managed copy.
    pub fn is_development(&self) -> bool {
        self.digests.is_none()
    }

    pub fn digests(&self) -> Option<&Digests> {
        self.digests.as_ref()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The manifest as written, with no `__MSG_` reference replaced. A package that localises should be read with
    /// [`Self::manifest_localised`].
    pub fn manifest(&self) -> Result<Manifest, ExtensionError> {
        Ok(Manifest::parse(&self.manifest_text()?)?)
    }

    fn manifest_text(&self) -> Result<String, ExtensionError> {
        let text = self.read_within_root(MANIFEST_FILE)?;
        let text = String::from_utf8(text)
            .map_err(|_| ExtensionError::NotUtf8(MANIFEST_FILE.to_owned()))?;
        // Chrome allows a byte order mark and the JSON parser does not.
        Ok(text.trim_start_matches('\u{feff}').to_owned())
    }

    fn manifest_value(&self) -> Result<serde_json::Value, ExtensionError> {
        serde_json::from_str(&self.manifest_text()?)
            .map_err(|error| ExtensionError::State(error.to_string()))
    }

    /// The package's catalogs merged for `ui`, or `None` if it does not localise. Every locale of the package is
    /// validated, so a broken one fails here.
    pub fn catalogs(&self, ui: &UiLocale) -> Result<Option<Catalogs>, ExtensionError> {
        let manifest = self.manifest_value()?;
        let default_locale = manifest
            .get("default_locale")
            .and_then(|value| value.as_str());
        Ok(Catalogs::load(self, default_locale, ui)?)
    }

    /// The manifest with its `__MSG_name__` references replaced for `ui`.
    pub fn manifest_localised(&self, ui: &UiLocale) -> Result<Manifest, ExtensionError> {
        Ok(Manifest::parse(&self.manifest_json_localised(ui)?)?)
    }

    /// `manifest_json` with the references replaced: what `chrome.runtime.getManifest()` returns.
    pub fn manifest_json_localised(&self, ui: &UiLocale) -> Result<String, ExtensionError> {
        let mut manifest = self.manifest_value()?;
        if let Some(catalogs) = self.catalogs(ui)? {
            catalogs.localise_manifest(&mut manifest)?;
        }
        Ok(manifest.to_string())
    }

    /// The manifest as JSON, for `chrome.runtime.getManifest()`: the file as written, parsed and written out again so
    /// the engine is handed a single well-formed value rather than text with a byte order mark or trailing commas.
    pub fn manifest_json(&self) -> Result<String, ExtensionError> {
        let text = self.read_within_root(MANIFEST_FILE)?;
        let text = String::from_utf8(text)
            .map_err(|_| ExtensionError::NotUtf8(MANIFEST_FILE.to_owned()))?;
        let value: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|error| ExtensionError::State(error.to_string()))?;
        Ok(value.to_string())
    }

    /// Reads a package file named by the manifest.
    pub fn read(&self, path: &ResourcePath) -> Result<Vec<u8>, ExtensionError> {
        self.read_within_root(path.as_str())
    }

    /// Reads a package file as script or style source.
    pub fn read_text(&self, path: &ResourcePath) -> Result<String, ExtensionError> {
        String::from_utf8(self.read(path)?)
            .map_err(|_| ExtensionError::NotUtf8(path.as_str().to_owned()))
    }

    // `name` is either the fixed manifest name or a `ResourcePath`, whose parser already refused
    // `..`, absolute and encoded forms. The canonical containment check below does not rely on that.
    fn read_within_root(&self, name: &str) -> Result<Vec<u8>, ExtensionError> {
        let candidate = self.root.join(name);
        let resolved = candidate
            .canonicalize()
            .map_err(|source| ExtensionError::io(&candidate, source))?;
        if !resolved.starts_with(&self.root) {
            return Err(ExtensionError::OutsideExtension(name.to_owned()));
        }
        let metadata =
            fs::metadata(&resolved).map_err(|source| ExtensionError::io(&resolved, source))?;
        if !metadata.is_file() {
            return Err(ExtensionError::NotAFile(name.to_owned()));
        }
        if metadata.len() > MAX_RESOURCE_BYTES {
            return Err(ExtensionError::TooLarge {
                path: name.to_owned(),
                size: metadata.len(),
                limit: MAX_RESOURCE_BYTES,
            });
        }
        // Bound the read itself: the size above was checked before the file could change.
        let file =
            fs::File::open(&resolved).map_err(|source| ExtensionError::io(&resolved, source))?;
        let mut bytes = Vec::new();
        file.take(MAX_RESOURCE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|source| ExtensionError::io(&resolved, source))?;
        if bytes.len() as u64 > MAX_RESOURCE_BYTES {
            return Err(ExtensionError::TooLarge {
                path: name.to_owned(),
                size: bytes.len() as u64,
                limit: MAX_RESOURCE_BYTES,
            });
        }
        if let Some(digests) = &self.digests {
            // What was read is what is checked, so a swap after the checks above changes nothing.
            if digests.get(name).map(String::as_str) != Some(hex_digest(&bytes).as_str()) {
                return Err(ExtensionError::IntegrityViolation(name.to_owned()));
            }
        }
        Ok(bytes)
    }
}

impl LocaleSource for ExtensionPackage {
    fn locale_directories(&self) -> Result<Option<Vec<String>>, I18nError> {
        let prefix = format!("{LOCALES_DIR}/");
        // A managed package's files are its digests, so its directories are read from them and not from the disk.
        if let Some(digests) = &self.digests {
            let mut found = std::collections::BTreeSet::new();
            let mut any = false;
            for name in digests.keys().filter_map(|name| name.strip_prefix(&prefix)) {
                any = true;
                if let Some((directory, _)) = name.split_once('/') {
                    found.insert(directory.to_owned());
                }
            }
            return Ok(any.then(|| found.into_iter().collect()));
        }
        let directory = self.root.join(LOCALES_DIR);
        // The directory and each entry are resolved, so a link out of the package is not followed.
        let Ok(resolved) = directory.canonicalize() else {
            return Ok(None);
        };
        if !resolved.starts_with(&self.root) || !resolved.is_dir() {
            return Ok(None);
        }
        let entries = fs::read_dir(&resolved)
            .map_err(|_| I18nError::CatalogMissing(LOCALES_DIR.to_owned()))?;
        Ok(Some(
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .path()
                        .canonicalize()
                        .is_ok_and(|path| path.starts_with(&self.root) && path.is_dir())
                })
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect(),
        ))
    }

    fn catalog_text(&self, locale: &str) -> Result<Option<String>, I18nError> {
        let name = format!("{LOCALES_DIR}/{locale}/{MESSAGES_FILE}");
        match self.read_within_root(&name) {
            Ok(bytes) => {
                String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| I18nError::CatalogInvalid {
                        locale: locale.to_owned(),
                        reason: "not valid UTF-8".to_owned(),
                    })
            }
            Err(ExtensionError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(ExtensionError::NotAFile(_)) => Ok(None),
            Err(error) => Err(I18nError::CatalogInvalid {
                locale: locale.to_owned(),
                reason: error.to_string(),
            }),
        }
    }
}

pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(directory: &Path, name: &str, contents: &str) {
        let path = directory.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn package_with(files: &[(&str, &str)]) -> (tempfile::TempDir, ExtensionPackage) {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "manifest.json",
            r#"{"manifest_version":3,"name":"t","version":"1"}"#,
        );
        for (name, contents) in files {
            write(directory.path(), name, contents);
        }
        let package = ExtensionPackage::open(directory.path()).unwrap();
        (directory, package)
    }

    fn resource(text: &str) -> ResourcePath {
        ResourcePath::parse(text).unwrap()
    }

    #[test]
    fn reads_the_manifest_and_files_inside_the_package() {
        let (_guard, package) = package_with(&[("js/a.js", "1+1")]);
        assert_eq!(package.manifest().unwrap().name, "t");
        assert_eq!(package.read_text(&resource("js/a.js")).unwrap(), "1+1");
    }

    #[test]
    fn a_byte_order_mark_is_tolerated() {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "manifest.json",
            "\u{feff}{\"manifest_version\":3,\"name\":\"t\",\"version\":\"1\"}",
        );
        let package = ExtensionPackage::open(directory.path()).unwrap();
        assert!(package.manifest().is_ok());
    }

    #[test]
    fn a_directory_without_a_manifest_is_not_a_package() {
        let directory = tempfile::tempdir().unwrap();
        assert!(ExtensionPackage::open(directory.path()).is_err());
        assert!(ExtensionPackage::open(&directory.path().join("missing")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_that_leave_the_package_are_refused() {
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "secret");
        let (guard, package) = package_with(&[]);
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            guard.path().join("leak.js"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), guard.path().join("linked")).unwrap();

        assert!(matches!(
            package.read(&resource("leak.js")),
            Err(ExtensionError::OutsideExtension(_))
        ));
        assert!(matches!(
            package.read(&resource("linked/secret.txt")),
            Err(ExtensionError::OutsideExtension(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_that_stay_inside_the_package_are_fine() {
        let (guard, package) = package_with(&[("real.js", "ok")]);
        std::os::unix::fs::symlink(guard.path().join("real.js"), guard.path().join("alias.js"))
            .unwrap();
        assert_eq!(package.read_text(&resource("alias.js")).unwrap(), "ok");
    }

    #[test]
    fn directories_missing_files_and_huge_files_are_refused() {
        let (_guard, package) = package_with(&[("dir/file.js", "x")]);
        assert!(matches!(
            package.read(&resource("dir")),
            Err(ExtensionError::NotAFile(_))
        ));
        assert!(matches!(
            package.read(&resource("nope.js")),
            Err(ExtensionError::Io { .. })
        ));

        let huge = tempfile::tempdir().unwrap();
        write(
            huge.path(),
            "manifest.json",
            r#"{"manifest_version":3,"name":"t","version":"1"}"#,
        );
        let file = fs::File::create(huge.path().join("big.js")).unwrap();
        file.set_len(MAX_RESOURCE_BYTES + 1).unwrap();
        let package = ExtensionPackage::open(huge.path()).unwrap();
        assert!(matches!(
            package.read(&resource("big.js")),
            Err(ExtensionError::TooLarge { .. })
        ));
    }

    #[test]
    fn invalid_utf8_is_not_script_source() {
        let (guard, package) = package_with(&[]);
        fs::write(guard.path().join("bin.js"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(matches!(
            package.read_text(&resource("bin.js")),
            Err(ExtensionError::NotUtf8(_))
        ));
    }
}
