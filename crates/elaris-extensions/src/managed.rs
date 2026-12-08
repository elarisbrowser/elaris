// SPDX-License-Identifier: GPL-3.0-only

//! Installing a package into browser-managed storage.
//!
//! A directory the developer is editing can change under the runtime at any moment, so it is only
//! ever treated as a development install. A normal install copies the package once into a
//! directory the browser owns, records the digest of every file, and from then on reads only the
//! copy and only bytes that match. Stored files are made read-only so another process cannot
//! change them by accident; the digests are what catches a change made on purpose.
//!
//! This protects a package against changes to its files. It does not protect against someone who
//! can also rewrite the browser's own saved state, where the digests live.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ExtensionError;
use crate::package::{Digests, ExtensionPackage, MAX_RESOURCE_BYTES, hex_digest};

/// More than this many files, or this many bytes in all, is not an extension this runtime installs.
const MAX_FILES: usize = 10_000;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Copies the package at `source` to `<store>/<name>/<tree digest>` and opens the copy.
///
/// Symlinks and special files are refused rather than followed, so the copy contains exactly the
/// bytes that were hashed. Installing the same content twice reuses the same directory.
pub fn install(
    source: &ExtensionPackage,
    store: &Path,
    name: &str,
) -> Result<ExtensionPackage, ExtensionError> {
    let mut files = Vec::new();
    collect(source.root(), Path::new(""), &mut files)?;
    if files.len() > MAX_FILES {
        return Err(too_large(
            source.root(),
            files.len() as u64,
            MAX_FILES as u64,
        ));
    }

    let mut digests = Digests::new();
    let mut contents = Vec::new();
    let mut total = 0u64;
    for relative in files {
        let bytes = read_regular(&source.root().join(&relative))?;
        total += bytes.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(too_large(source.root(), total, MAX_TOTAL_BYTES));
        }
        let key = relative_name(&relative);
        digests.insert(key, hex_digest(&bytes));
        contents.push((relative, bytes));
    }

    let destination = store.join(name).join(tree_digest(&digests));
    if !destination.exists() {
        write_copy(&destination, &contents)?;
    }
    ExtensionPackage::open_managed(&destination, digests)
}

fn collect(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> Result<(), ExtensionError> {
    let directory = root.join(relative);
    for entry in
        fs::read_dir(&directory).map_err(|source| ExtensionError::io(&directory, source))?
    {
        let entry = entry.map_err(|source| ExtensionError::io(&directory, source))?;
        let path = relative.join(entry.file_name());
        // `file_type` does not follow symlinks, so a link is seen as a link.
        let kind = entry
            .file_type()
            .map_err(|source| ExtensionError::io(entry.path(), source))?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            files.push(path);
        } else {
            return Err(ExtensionError::NotAnExtensionDirectory(
                entry.path(),
                "contains a symlink or special file",
            ));
        }
        if files.len() > MAX_FILES {
            break;
        }
    }
    Ok(())
}

fn read_regular(path: &Path) -> Result<Vec<u8>, ExtensionError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| ExtensionError::io(path, source))?;
    if !metadata.is_file() {
        return Err(ExtensionError::NotAFile(path.display().to_string()));
    }
    if metadata.len() > MAX_RESOURCE_BYTES {
        return Err(too_large(path, metadata.len(), MAX_RESOURCE_BYTES));
    }
    fs::read(path).map_err(|source| ExtensionError::io(path, source))
}

fn write_copy(destination: &Path, contents: &[(PathBuf, Vec<u8>)]) -> Result<(), ExtensionError> {
    // Build beside the destination and rename, so a crash never leaves a half-written package
    // under the name that restore looks for.
    let staging = destination.with_extension("installing");
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|source| ExtensionError::io(&staging, source))?;
    }
    for (relative, bytes) in contents {
        let path = staging.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ExtensionError::io(parent, source))?;
        }
        fs::write(&path, bytes).map_err(|source| ExtensionError::io(&path, source))?;
        let mut permissions = fs::metadata(&path)
            .map_err(|source| ExtensionError::io(&path, source))?
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions)
            .map_err(|source| ExtensionError::io(&path, source))?;
    }
    fs::rename(&staging, destination).map_err(|source| ExtensionError::io(destination, source))
}

/// One name for one exact set of files: the digest of the sorted `name:digest` lines.
fn tree_digest(digests: &Digests) -> String {
    let listing: String = digests
        .iter()
        .map(|(name, digest)| format!("{name}:{digest}\n"))
        .collect();
    hex_digest(listing.as_bytes())
}

fn relative_name(relative: &Path) -> String {
    relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn too_large(path: &Path, size: u64, limit: u64) -> ExtensionError {
    ExtensionError::TooLarge {
        path: path.display().to_string(),
        size,
        limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> (tempfile::TempDir, ExtensionPackage) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1"}"#,
        )
        .unwrap();
        fs::create_dir(directory.path().join("js")).unwrap();
        fs::write(directory.path().join("js/a.js"), "A").unwrap();
        let package = ExtensionPackage::open(directory.path()).unwrap();
        (directory, package)
    }

    #[test]
    fn a_managed_copy_reads_what_was_installed_even_if_the_source_changes() {
        let (directory, package) = source();
        let store = tempfile::tempdir().unwrap();
        let managed = install(&package, store.path(), "id").unwrap();
        assert!(!managed.is_development());
        assert!(package.is_development());

        fs::write(directory.path().join("js/a.js"), "CHANGED").unwrap();
        let path = elaris_webext_manifest::ResourcePath::parse("js/a.js").unwrap();
        assert_eq!(managed.read_text(&path).unwrap(), "A");
    }

    #[test]
    fn a_managed_file_changed_after_install_is_refused() {
        let (_directory, package) = source();
        let store = tempfile::tempdir().unwrap();
        let managed = install(&package, store.path(), "id").unwrap();
        let file = managed.root().join("js/a.js");
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&file, permissions).unwrap();
        fs::write(&file, "EVIL").unwrap();

        let path = elaris_webext_manifest::ResourcePath::parse("js/a.js").unwrap();
        assert!(matches!(
            managed.read(&path),
            Err(ExtensionError::IntegrityViolation(_))
        ));
    }

    #[test]
    fn a_file_added_after_install_is_not_part_of_the_package() {
        let (_directory, package) = source();
        let store = tempfile::tempdir().unwrap();
        let managed = install(&package, store.path(), "id").unwrap();
        fs::write(managed.root().join("js/extra.js"), "X").unwrap();
        let path = elaris_webext_manifest::ResourcePath::parse("js/extra.js").unwrap();
        assert!(matches!(
            managed.read(&path),
            Err(ExtensionError::IntegrityViolation(_))
        ));
    }

    #[test]
    fn reopening_checks_every_file() {
        let (_directory, package) = source();
        let store = tempfile::tempdir().unwrap();
        let managed = install(&package, store.path(), "id").unwrap();
        let digests = managed.digests().unwrap().clone();
        assert!(ExtensionPackage::open_managed(managed.root(), digests.clone()).is_ok());

        let file = managed.root().join("js/a.js");
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&file, permissions).unwrap();
        fs::write(&file, "EVIL").unwrap();
        assert!(ExtensionPackage::open_managed(managed.root(), digests).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_copied() {
        let (directory, package) = source();
        std::os::unix::fs::symlink("/etc/hosts", directory.path().join("link.js")).unwrap();
        let store = tempfile::tempdir().unwrap();
        assert!(install(&package, store.path(), "id").is_err());
    }

    #[test]
    fn installing_the_same_content_twice_reuses_the_directory() {
        let (_directory, package) = source();
        let store = tempfile::tempdir().unwrap();
        let first = install(&package, store.path(), "id").unwrap();
        let second = install(&package, store.path(), "id").unwrap();
        assert_eq!(first.root(), second.root());
    }
}
