// SPDX-License-Identifier: GPL-3.0-only

//! What an extension has been allowed to do, as opposed to what its manifest asks for.
//!
//! A manifest is a request. Grants are the decision, they are stored apart from the manifest, and
//! every enforcement point reads them rather than the manifest. Reloading an extension can only
//! shrink what was granted: the saved grants are intersected with the new manifest's requests.

use std::collections::BTreeSet;

use elaris_webext_manifest::{ApiPermission, Manifest, MatchPattern, MatchPatternSet};
use url::Url;

/// How much of a manifest's request to grant when an extension is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantPolicy {
    /// Nothing; the user grants sites and permissions afterwards.
    Nothing,
    /// The page patterns the manifest asks for up front and the API permissions Elaris implements.
    /// This is how a developer loads their own unpacked extension.
    Requested,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    hosts: Vec<MatchPattern>,
    apis: BTreeSet<ApiPermission>,
    private_browsing: bool,
    /// Access to `file:` pages, which a host pattern such as `<all_urls>` never implies.
    file_access: bool,
}

impl Grants {
    pub fn for_manifest(manifest: &Manifest, policy: GrantPolicy) -> Self {
        match policy {
            GrantPolicy::Nothing => Self::default(),
            GrantPolicy::Requested => Self {
                hosts: manifest.requested_hosts(),
                apis: manifest
                    .permissions
                    .iter()
                    .filter(|permission| permission.is_supported())
                    .cloned()
                    .collect(),
                private_browsing: false,
                file_access: false,
            },
        }
    }

    /// Rebuilds grants that were saved, keeping only what the manifest still asks for and what is
    /// still supported. A saved host that the manifest no longer requests is dropped.
    pub fn restore(
        manifest: &Manifest,
        hosts: &[String],
        apis: &[String],
        private_browsing: bool,
        file_access: bool,
    ) -> Self {
        let requested_hosts: BTreeSet<String> = manifest
            .requested_hosts()
            .iter()
            .chain(manifest.optional_host_permissions.iter())
            .map(ToString::to_string)
            .collect();
        let requested_apis: BTreeSet<&ApiPermission> = manifest
            .permissions
            .iter()
            .chain(&manifest.optional_permissions)
            .collect();
        Self {
            hosts: hosts
                .iter()
                .filter(|host| requested_hosts.contains(*host))
                .filter_map(|host| MatchPattern::parse(host).ok())
                .collect(),
            apis: apis
                .iter()
                .filter_map(|name| ApiPermission::parse(name).ok())
                .filter(|permission| {
                    permission.is_supported() && requested_apis.contains(permission)
                })
                .collect(),
            private_browsing,
            file_access,
        }
    }

    /// Whether the extension may read and change the page at `url`. Local files need their own
    /// grant on top of a matching pattern, as in Chrome's "allow access to file URLs".
    pub fn allows_host(&self, url: &Url) -> bool {
        (self.file_access || url.scheme() != "file")
            && self.hosts.iter().any(|pattern| pattern.matches(url))
    }

    pub fn allows_file_access(&self) -> bool {
        self.file_access
    }

    pub fn set_file_access(&mut self, allowed: bool) {
        self.file_access = allowed;
    }

    pub fn allows_api(&self, permission: &ApiPermission) -> bool {
        permission.is_supported() && self.apis.contains(permission)
    }

    pub fn allows_private_browsing(&self) -> bool {
        self.private_browsing
    }

    pub fn set_private_browsing(&mut self, allowed: bool) {
        self.private_browsing = allowed;
    }

    /// The granted patterns that the manifest also asked for as `host_permissions` (or as optional ones): the hosts the
    /// extension's own pages and worker may read without the host's consent (CORS). The pages a content script runs on
    /// say where it runs and never grant network access, so they are left out unless the extension asked for them as
    /// host permissions too. A user grant that narrows what was asked for narrows this too.
    pub fn network_hosts(&self, manifest: &Manifest) -> Vec<String> {
        let asked: BTreeSet<String> = manifest
            .host_permissions
            .iter()
            .chain(manifest.optional_host_permissions.iter())
            .map(ToString::to_string)
            .collect();
        // A pattern granted twice (as a host permission and as a script match) is one host.
        let mut seen = BTreeSet::new();
        self.hosts
            .iter()
            .map(ToString::to_string)
            .filter(|host| asked.contains(host) && seen.insert(host.clone()))
            .map(|host| canonical_host(&host))
            .collect()
    }

    pub fn host_patterns(&self) -> Vec<String> {
        self.hosts.iter().map(ToString::to_string).collect()
    }

    pub fn api_names(&self) -> Vec<String> {
        self.apis.iter().map(ToString::to_string).collect()
    }

    pub fn hosts(&self) -> Result<MatchPatternSet, elaris_webext_manifest::ManifestError> {
        MatchPatternSet::parse(self.hosts.iter().map(MatchPattern::as_str))
    }
}

/// The pattern with an IPv6 literal written as a URL serializes it (`[0:0:0:0:0:0:0:1]` as `[::1]`), which is how the
/// engine spells the host of a request. The manifest accepts any spelling; the engine compares text.
fn canonical_host(pattern: &str) -> String {
    let Some((scheme, rest)) = pattern.split_once("://") else {
        return pattern.to_owned();
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let Some(close) = authority
        .starts_with('[')
        .then(|| authority.find(']'))
        .flatten()
    else {
        return pattern.to_owned();
    };
    match url::Host::parse(&authority[..=close]) {
        Ok(host) => format!("{scheme}://{host}{}{path}", &authority[close + 1..]),
        Err(_) => pattern.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> Manifest {
        Manifest::parse(&format!(
            r#"{{"manifest_version":3,"name":"t","version":"1",{extra}}}"#
        ))
        .unwrap()
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    const REQUEST: &str = r#""host_permissions":["https://h.test/*"],
        "optional_host_permissions":["https://o.test/*"],
        "permissions":["storage"],
        "content_scripts":[{"matches":["https://c.test/*"],"js":["a.js"]}]"#;

    #[test]
    fn nothing_grants_nothing() {
        let grants = Grants::for_manifest(&manifest(REQUEST), GrantPolicy::Nothing);
        assert!(!grants.allows_host(&url("https://h.test/")));
        assert!(!grants.allows_host(&url("https://c.test/")));
    }

    #[test]
    fn network_hosts_are_the_granted_host_permissions_and_never_a_content_scripts_pages() {
        let manifest = manifest(REQUEST);
        let requested = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        // `https://c.test/*` is granted for the content script to run on, and is not a host permission.
        assert!(requested.allows_host(&url("https://c.test/x")));
        assert_eq!(requested.network_hosts(&manifest), ["https://h.test/*"]);
        // Nothing granted, nothing to read without consent.
        let none = Grants::for_manifest(&manifest, GrantPolicy::Nothing);
        assert!(none.network_hosts(&manifest).is_empty());
    }

    #[test]
    fn an_ipv6_host_is_sent_to_the_engine_as_a_request_url_spells_it() {
        let manifest = manifest(
            r#""host_permissions":["http://[0:0:0:0:0:0:0:1]:8080/*","http://[::1]/*","https://h.test/*"]"#,
        );
        let grants = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        assert_eq!(
            grants.network_hosts(&manifest),
            ["http://[::1]:8080/*", "http://[::1]/*", "https://h.test/*"]
        );
    }

    #[test]
    fn a_host_permission_that_is_also_a_script_match_is_still_a_network_host() {
        let manifest = manifest(
            r#""host_permissions":["https://both.test/*"],
            "content_scripts":[{"matches":["https://both.test/*"],"js":["a.js"]}]"#,
        );
        let grants = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        assert_eq!(grants.network_hosts(&manifest), ["https://both.test/*"]);
    }

    #[test]
    fn a_restored_grant_the_manifest_no_longer_asks_for_is_not_a_network_host() {
        let old = manifest(r#""host_permissions":["https://h.test/*","https://gone.test/*"]"#);
        let saved = Grants::for_manifest(&old, GrantPolicy::Requested);
        let new = manifest(r#""host_permissions":["https://h.test/*"]"#);
        let restored = Grants::restore(&new, &saved.host_patterns(), &[], false, false);
        assert_eq!(restored.network_hosts(&new), ["https://h.test/*"]);
    }

    #[test]
    fn requested_grants_the_up_front_hosts_but_not_optional_ones() {
        let grants = Grants::for_manifest(&manifest(REQUEST), GrantPolicy::Requested);
        assert!(grants.allows_host(&url("https://h.test/x")));
        assert!(grants.allows_host(&url("https://c.test/x")));
        assert!(!grants.allows_host(&url("https://o.test/x")));
        assert!(!grants.allows_host(&url("https://other.test/")));
    }

    #[test]
    fn unsupported_api_permissions_are_never_granted() {
        let manifest = manifest(r#""permissions":["bookmarks","storage"]"#);
        let grants = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        assert_eq!(grants.api_names(), ["storage"]);
        assert!(grants.allows_api(&manifest.permissions[1]));
        assert!(!grants.allows_api(&manifest.permissions[0]));
    }

    #[test]
    fn a_supported_permission_is_granted_only_by_a_policy_that_grants_it() {
        let manifest = manifest(REQUEST);
        let none = Grants::for_manifest(&manifest, GrantPolicy::Nothing);
        assert!(!none.allows_api(&manifest.permissions[0]));
        let requested = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        assert!(requested.allows_api(&manifest.permissions[0]));
    }

    #[test]
    fn private_browsing_is_off_until_granted() {
        let mut grants = Grants::for_manifest(&manifest(REQUEST), GrantPolicy::Requested);
        assert!(!grants.allows_private_browsing());
        grants.set_private_browsing(true);
        assert!(grants.allows_private_browsing());
    }

    #[test]
    fn restore_keeps_only_what_the_manifest_still_requests() {
        let manifest = manifest(r#""host_permissions":["https://h.test/*"]"#);
        let grants = Grants::restore(
            &manifest,
            &[
                "https://h.test/*".into(),
                "https://evil.test/*".into(),
                "bad".into(),
            ],
            &["storage".into(), "nonsense".into()],
            true,
            false,
        );
        assert_eq!(grants.host_patterns(), ["https://h.test/*"]);
        assert!(grants.api_names().is_empty());
        assert!(grants.allows_private_browsing());
    }

    #[test]
    fn local_files_need_their_own_grant_even_under_all_urls() {
        let manifest = manifest(r#""host_permissions":["<all_urls>"]"#);
        let mut grants = Grants::for_manifest(&manifest, GrantPolicy::Requested);
        assert!(grants.allows_host(&url("https://a.test/")));
        assert!(!grants.allows_host(&url("file:///tmp/a.html")));
        assert!(!grants.allows_file_access());

        grants.set_file_access(true);
        assert!(grants.allows_host(&url("file:///tmp/a.html")));
        // The grant lifts the gate; it does not add hosts the manifest never asked for.
        let narrow = Grants::restore(
            &self::manifest(r#""host_permissions":["https://h.test/*"]"#),
            &["https://h.test/*".into()],
            &[],
            false,
            true,
        );
        assert!(!narrow.allows_host(&url("file:///tmp/a.html")));
    }

    #[test]
    fn restore_accepts_a_granted_optional_host() {
        let manifest = manifest(r#""optional_host_permissions":["https://o.test/*"]"#);
        let grants = Grants::restore(&manifest, &["https://o.test/*".into()], &[], false, false);
        assert!(grants.allows_host(&url("https://o.test/")));
    }
}
