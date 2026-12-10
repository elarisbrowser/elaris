// SPDX-License-Identifier: GPL-3.0-only

//! API permissions named in a manifest.
//!
//! A name this module does not know is an error, so a typo or a permission invented after this list
//! was written can never be mistaken for one that was granted. A name it does know may still have no
//! implementation behind it; [`ApiPermission::is_supported`] says which, and nothing unsupported is
//! ever granted.

use std::fmt;

use crate::error::ManifestError;

/// Every API permission Chromium defines for Manifest V3 extensions that Elaris recognises.
const KNOWN: &[&str] = &[
    "activeTab",
    "alarms",
    "audio",
    "background",
    "bookmarks",
    "browsingData",
    "certificateProvider",
    "clipboardRead",
    "clipboardWrite",
    "contentSettings",
    "contextMenus",
    "cookies",
    "debugger",
    "declarativeContent",
    "declarativeNetRequest",
    "declarativeNetRequestFeedback",
    "declarativeNetRequestWithHostAccess",
    "desktopCapture",
    "documentScan",
    "downloads",
    "downloads.open",
    "downloads.ui",
    "favicon",
    "fileBrowserHandler",
    "fileSystemProvider",
    "fontSettings",
    "gcm",
    "geolocation",
    "history",
    "identity",
    "identity.email",
    "idle",
    "loginState",
    "management",
    "nativeMessaging",
    "notifications",
    "offscreen",
    "pageCapture",
    "platformKeys",
    "power",
    "printerProvider",
    "printing",
    "printingMetrics",
    "privacy",
    "processes",
    "proxy",
    "readingList",
    "scripting",
    "search",
    "sessions",
    "sidePanel",
    "storage",
    "system.cpu",
    "system.display",
    "system.memory",
    "system.storage",
    "tabCapture",
    "tabGroups",
    "tabs",
    "topSites",
    "tts",
    "ttsEngine",
    "unlimitedStorage",
    "vpnProvider",
    "wallpaper",
    "webAuthenticationProxy",
    "webNavigation",
    "webRequest",
    "webRequestAuthProvider",
    "webRequestBlocking",
];

/// The permissions Elaris implements. Static content scripts need none; `chrome.runtime` needs none either. Each API
/// that lands adds its permission here.
const SUPPORTED: &[&str] = &["activeTab", "storage", "tabs", "unlimitedStorage"];

/// A recognised API permission, such as `storage` or `tabs`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ApiPermission(String);

impl ApiPermission {
    pub fn parse(name: &str) -> Result<Self, ManifestError> {
        if KNOWN.contains(&name) {
            Ok(Self(name.to_owned()))
        } else {
            Err(ManifestError::UnknownPermission(name.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether Elaris implements the API this permission guards.
    pub fn is_supported(&self) -> bool {
        SUPPORTED.contains(&self.0.as_str())
    }
}

impl fmt::Display for ApiPermission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_parse_and_unknown_names_fail() {
        assert_eq!(ApiPermission::parse("storage").unwrap().as_str(), "storage");
        assert_eq!(
            ApiPermission::parse("sotrage"),
            Err(ManifestError::UnknownPermission("sotrage".into()))
        );
        assert!(ApiPermission::parse("").is_err());
        assert!(ApiPermission::parse("Storage").is_err());
    }

    #[test]
    fn the_known_list_has_no_duplicates_and_supported_names_are_known() {
        let mut sorted = KNOWN.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), KNOWN.len());
        assert!(SUPPORTED.iter().all(|name| KNOWN.contains(name)));
    }

    #[test]
    fn only_permissions_with_an_api_behind_them_are_supported() {
        assert!(!ApiPermission::parse("bookmarks").unwrap().is_supported());
        assert!(ApiPermission::parse("storage").unwrap().is_supported());
        assert!(
            ApiPermission::parse("unlimitedStorage")
                .unwrap()
                .is_supported()
        );
    }
}
