// SPDX-License-Identifier: GPL-3.0-only

use thiserror::Error;

/// Why a manifest, ID or match pattern was refused.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManifestError {
    #[error("the manifest is not valid JSON: {0}")]
    Json(String),
    #[error("manifest_version {0} is not supported; only version 3 is")]
    UnsupportedManifestVersion(u32),
    #[error("the manifest has no `{0}`")]
    MissingField(&'static str),
    #[error("`{field}` is invalid: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("`{0}` is not a known permission")]
    UnknownPermission(String),
    #[error("`{0}` is not a valid extension ID")]
    InvalidId(String),
    #[error("the manifest `key` is not valid base64")]
    InvalidKey,
    #[error("`{pattern}` is not a valid match pattern: {reason}")]
    InvalidMatchPattern {
        pattern: String,
        reason: &'static str,
    },
    #[error("{0} is not supported yet")]
    Unsupported(String),
}
