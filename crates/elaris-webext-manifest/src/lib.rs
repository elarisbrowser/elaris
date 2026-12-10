// SPDX-License-Identifier: GPL-3.0-only

//! What an extension is, before anything runs it.
//!
//! This crate turns a `manifest.json` into a validated [`Manifest`], derives a stable
//! [`ExtensionId`], and parses the [`MatchPattern`]s and [`ApiPermission`]s that decide what the
//! extension may touch. It never reads files and knows nothing about the engine, so every rule here is
//! testable on its own. The browser-side runtime that loads, enables and injects extensions is
//! `elaris-extensions`.

mod csp;
mod error;
mod id;
mod manifest;
mod match_pattern;
mod permission;
mod resource_path;
mod web_accessible;

pub use csp::{ContentSecurityPolicy, DEFAULT_EXTENSION_PAGES};
pub use error::ManifestError;
pub use id::ExtensionId;
pub use manifest::{
    BackgroundWorker, ContentScript, Diagnostic, Manifest, ManifestVersion, RunAt, WorkerKind,
};
pub use match_pattern::{MatchPattern, MatchPatternSet};
pub use permission::ApiPermission;
pub use resource_path::ResourcePath;
pub use web_accessible::{Addressing, Requester, WebAccessibleResources};
