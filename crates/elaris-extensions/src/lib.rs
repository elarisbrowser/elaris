// SPDX-License-Identifier: GPL-3.0-only

//! The browser-process side of WebExtensions.
//!
//! * [`ExtensionPackage`] reads an unpacked extension and is the only code that touches its files.
//! * [`Grants`] records what the user allowed, separately from what the manifest asks.
//! * [`Registry`] holds installed extensions and advances a generation on every enable and disable.
//! * [`injection::plan`] decides which content scripts run in a document.
//! * [`Storage`] holds what extensions keep with `chrome.storage`, and the rules for it.
//! * [`resources`] decides which package files a document may load over `chrome-extension://`.
//! * [`Controller`] ties the registry to an [`Engine`], which `src/extensions` implements over
//!   Ladybird.
//!
//! Nothing here runs JavaScript or links an engine. Extension code executes in an isolated world
//! inside the web engine's renderer process; this crate only decides what it may be handed.

pub mod browser;
mod controller;
mod dynamic_url;
pub mod environment;
mod error;
mod grants;
pub mod i18n;
pub mod injection;
mod managed;
mod package;
mod registry;
pub mod resources;
mod storage;
mod store;

pub use controller::{
    Controller, Engine, InstallReason, Registration, RuntimeEvent, WorkerEvent, WorkerStart,
};
pub use error::ExtensionError;
pub use grants::{GrantPolicy, Grants};
pub use i18n::{Catalogs, I18nError, UiLocale};
pub use injection::{DocumentContext, DocumentId, Injection, ScriptSource, Skipped};
pub use package::{Digests, ExtensionPackage, MAX_RESOURCE_BYTES};
pub use registry::{Extension, Generation, Registry};
pub use storage::{
    AccessLevel, Area, Change, Operation, Outcome, Policy, QUOTA_BYTES, Request, Storage,
    parse_request,
};
pub use store::RestoreFailure;
