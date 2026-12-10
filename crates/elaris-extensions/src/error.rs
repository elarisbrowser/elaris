// SPDX-License-Identifier: GPL-3.0-only

use std::io;
use std::path::PathBuf;

use elaris_webext_manifest::{ExtensionId, ManifestError};
use thiserror::Error;

use crate::i18n::I18nError;

#[derive(Debug, Error)]
pub enum ExtensionError {
    #[error("{0} is not an extension directory: {1}")]
    NotAnExtensionDirectory(PathBuf, &'static str),
    #[error("the manifest was refused: {0}")]
    Manifest(#[from] ManifestError),
    #[error("`{0}` resolves outside the extension")]
    OutsideExtension(String),
    #[error("`{0}` is not a regular file")]
    NotAFile(String),
    #[error("the package's localisation was refused: {0}")]
    Localisation(#[from] I18nError),
    #[error("`{path}` is {size} bytes, over the {limit} byte limit")]
    TooLarge { path: String, size: u64, limit: u64 },
    #[error("{count} scripts match, over the limit of {limit} per document")]
    TooManyScripts { count: usize, limit: usize },
    #[error("`{0}` has changed since it was installed, or was never part of the package")]
    IntegrityViolation(String),
    #[error("a managed install needs the manifest `key`, which fixes the extension ID")]
    ManagedNeedsKey,
    #[error("`{0}` is not valid UTF-8")]
    NotUtf8(String),
    #[error("extension {0} is already installed")]
    AlreadyInstalled(ExtensionId),
    #[error("extension {0} is not installed")]
    NotInstalled(ExtensionId),
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not delete the stored data of {0}: {1}")]
    StoredData(ExtensionId, #[source] io::Error),
    #[error("the saved extension state is not valid: {0}")]
    State(String),
}

impl ExtensionError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
