// SPDX-License-Identifier: GPL-3.0-only

//! Manifest V3 parsing and validation.
//!
//! Parsing is strict about what Elaris acts on and loud about what it does not. A field that would
//! change what an extension may do, such as an unknown permission or a content script for the page's
//! own JavaScript world, fails the load. A feature that is simply not built yet is parsed, kept out
//! of the result, and reported as a [`Diagnostic`], so the extension loads without it and the user
//! can be told.

use serde::Deserialize;
use std::collections::BTreeMap;

use crate::csp::ContentSecurityPolicy;
use crate::error::ManifestError;
use crate::id::ExtensionId;
use crate::match_pattern::{MatchPattern, MatchPatternSet};
use crate::permission::ApiPermission;
use crate::resource_path::ResourcePath;
use crate::web_accessible::WebAccessibleResources;

/// The manifest versions the model can express. Only V3 is accepted today; V2 is a new arm here and
/// a new branch in [`Manifest::parse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestVersion {
    V3,
}

/// When in the document's life a content script runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunAt {
    DocumentStart,
    DocumentEnd,
    #[default]
    DocumentIdle,
}

/// Whether the extension may run in private browsing. `Spanning` is Chrome's default and is the only
/// mode Elaris accepts; private access is a per-extension grant that is off unless the user gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Incognito {
    #[default]
    Spanning,
    Split,
    NotAllowed,
}

/// A feature the manifest asks for that Elaris does not provide yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub feature: String,
    pub detail: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentScript {
    pub matches: MatchPatternSet,
    pub exclude_matches: MatchPatternSet,
    pub js: Vec<ResourcePath>,
    pub run_at: RunAt,
    pub all_frames: bool,
    pub match_about_blank: bool,
}

impl ContentScript {
    pub fn matches_url(&self, url: &url::Url) -> bool {
        self.matches.matches(url) && !self.exclude_matches.matches(url)
    }
}

/// How a background service worker's script is loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkerKind {
    #[default]
    Classic,
    /// `background.type: "module"`: the script may `import` other files of the package.
    Module,
}

/// `background.service_worker`: the extension's one background worker, a file of its own package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundWorker {
    pub script: ResourcePath,
    pub kind: WorkerKind,
}

/// The portion of Manifest V3's `action` that Elaris can expose in browser chrome.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Action {
    pub title: Option<String>,
    pub popup: Option<ResourcePath>,
    /// Size in CSS pixels to packaged resource. A single-string declaration is stored at size zero.
    pub icons: BTreeMap<u32, ResourcePath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: ManifestVersion,
    pub name: String,
    pub extension_version: String,
    pub description: Option<String>,
    /// Chrome's base64 public key, which fixes the extension's ID.
    pub key: Option<String>,
    pub permissions: Vec<ApiPermission>,
    pub optional_permissions: Vec<ApiPermission>,
    pub host_permissions: MatchPatternSet,
    pub optional_host_permissions: MatchPatternSet,
    pub content_scripts: Vec<ContentScript>,
    pub background: Option<BackgroundWorker>,
    /// Toolbar action metadata. An absent action still has a browser action with no popup.
    pub action: Option<Action>,
    /// Extension options page, preferring `options_ui.page` when both fields are present.
    pub options_page: Option<ResourcePath>,
    /// Manifest-level icons shown in extension listings.
    pub icons: BTreeMap<u32, ResourcePath>,
    /// Package files that pages outside the extension may load.
    pub web_accessible_resources: WebAccessibleResources,
    /// The policy of the extension's own pages.
    pub extension_pages_csp: ContentSecurityPolicy,
    pub diagnostics: Vec<Diagnostic>,
}

impl Manifest {
    pub fn parse(json: &str) -> Result<Self, ManifestError> {
        let raw: Raw =
            serde_json::from_str(json).map_err(|error| ManifestError::Json(error.to_string()))?;
        raw.validate()
    }

    /// The ID the manifest fixes, if it carries a `key`.
    pub fn key_id(&self) -> Result<Option<ExtensionId>, ManifestError> {
        self.key
            .as_deref()
            .map(ExtensionId::from_manifest_key)
            .transpose()
    }

    /// Every page pattern the extension asks for up front: its host permissions and the pages its
    /// content scripts run on. Optional host permissions are not included.
    pub fn requested_hosts(&self) -> Vec<MatchPattern> {
        let from_scripts = self
            .content_scripts
            .iter()
            .flat_map(|script| script.matches.iter());
        self.host_permissions
            .iter()
            .chain(from_scripts)
            .cloned()
            .collect()
    }
}

/// Manifest keys that Elaris recognises and does not implement. Each one found is a [`Diagnostic`].
const UNSUPPORTED_KEYS: &[(&str, &str)] = &[
    ("side_panel", "side panels are not implemented"),
    ("commands", "keyboard commands are not implemented"),
    (
        "externally_connectable",
        "messaging from pages and other extensions is not implemented",
    ),
    (
        "declarative_net_request",
        "declarativeNetRequest rulesets are not implemented",
    ),
    ("chrome_url_overrides", "page overrides are not implemented"),
    ("devtools_page", "DevTools pages are not implemented"),
    ("omnibox", "omnibox keywords are not implemented"),
    ("storage", "managed storage schemas are not implemented"),
];

#[derive(Deserialize)]
struct Raw {
    manifest_version: Option<u32>,
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    key: Option<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    optional_permissions: Vec<String>,
    #[serde(default)]
    host_permissions: Vec<String>,
    #[serde(default)]
    optional_host_permissions: Vec<String>,
    #[serde(default)]
    content_scripts: Vec<RawContentScript>,
    #[serde(default)]
    incognito: Incognito,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct RawContentScript {
    #[serde(default)]
    matches: Vec<String>,
    #[serde(default)]
    exclude_matches: Vec<String>,
    #[serde(default)]
    js: Vec<String>,
    #[serde(default)]
    css: Vec<String>,
    #[serde(default)]
    run_at: RunAt,
    #[serde(default)]
    all_frames: bool,
    #[serde(default)]
    match_about_blank: bool,
    world: Option<String>,
}

impl Raw {
    fn validate(self) -> Result<Manifest, ManifestError> {
        let version = match self.manifest_version {
            Some(3) => ManifestVersion::V3,
            Some(other) => return Err(ManifestError::UnsupportedManifestVersion(other)),
            None => return Err(ManifestError::MissingField("manifest_version")),
        };
        let name = required_text(self.name, "name")?;
        let extension_version = required_text(self.version, "version")?;
        validate_extension_version(&extension_version)?;

        // `split` needs a separate private profile. `not_allowed` is already what Elaris does by
        // default, and `spanning` is accepted because private access is a separate grant.
        if self.incognito == Incognito::Split {
            return Err(ManifestError::Unsupported("`incognito: split`".into()));
        }

        let mut diagnostics: Vec<Diagnostic> = UNSUPPORTED_KEYS
            .iter()
            .filter(|(key, _)| self.rest.contains_key(*key))
            .map(|(key, detail)| Diagnostic {
                feature: (*key).to_owned(),
                detail,
            })
            .collect();

        let extension_pages_csp =
            parse_csp(self.rest.get("content_security_policy"), &mut diagnostics)?;
        let web_accessible_resources = self
            .rest
            .get("web_accessible_resources")
            .map(WebAccessibleResources::parse)
            .transpose()?
            .unwrap_or_default();

        let mut content_scripts = Vec::with_capacity(self.content_scripts.len());
        for script in self.content_scripts {
            content_scripts.push(validate_content_script(script, &mut diagnostics)?);
        }

        let background = parse_background(self.rest.get("background"), &mut diagnostics)?;
        let action = parse_action(self.rest.get("action"))?;
        let options_page = parse_options_page(&self.rest)?;
        let icons = parse_icons(self.rest.get("icons"), "icons")?;

        Ok(Manifest {
            version,
            name,
            extension_version,
            description: self.description,
            key: self.key,
            permissions: parse_permissions(&self.permissions)?,
            optional_permissions: parse_permissions(&self.optional_permissions)?,
            host_permissions: MatchPatternSet::parse(&self.host_permissions)?,
            optional_host_permissions: MatchPatternSet::parse(&self.optional_host_permissions)?,
            content_scripts,
            background,
            action,
            options_page,
            icons,
            web_accessible_resources,
            extension_pages_csp,
            diagnostics,
        })
    }
}

fn parse_action(value: Option<&serde_json::Value>) -> Result<Option<Action>, ManifestError> {
    let invalid = |reason: &str| ManifestError::InvalidField {
        field: "action",
        reason: reason.into(),
    };
    let Some(value) = value else {
        return Ok(None);
    };
    let object = value.as_object().ok_or_else(|| invalid("not an object"))?;
    let title = object
        .get("default_title")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid("`default_title` is not a string"))
        })
        .transpose()?;
    let popup = object
        .get("default_popup")
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| invalid("`default_popup` is not a string"))
                .and_then(ResourcePath::parse)
        })
        .transpose()?;
    let icons = parse_icons(object.get("default_icon"), "action.default_icon")?;
    Ok(Some(Action {
        title,
        popup,
        icons,
    }))
}

fn parse_icons(
    value: Option<&serde_json::Value>,
    field: &'static str,
) -> Result<BTreeMap<u32, ResourcePath>, ManifestError> {
    let invalid = |reason: &str| ManifestError::InvalidField {
        field,
        reason: reason.into(),
    };
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let mut icons = BTreeMap::new();
    match value {
        serde_json::Value::String(path) => {
            icons.insert(0, ResourcePath::parse(path)?);
        }
        serde_json::Value::Object(entries) => {
            for (size, path) in entries {
                let size = size
                    .parse::<u32>()
                    .ok()
                    .filter(|size| *size > 0)
                    .ok_or_else(|| invalid("icon size is not a positive integer"))?;
                let path = path
                    .as_str()
                    .ok_or_else(|| invalid("icon path is not a string"))?;
                icons.insert(size, ResourcePath::parse(path)?);
            }
        }
        _ => return Err(invalid("expected a path string or size-to-path object")),
    }
    Ok(icons)
}

fn parse_options_page(
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<ResourcePath>, ManifestError> {
    let invalid = |reason: &str| ManifestError::InvalidField {
        field: "options_page",
        reason: reason.into(),
    };
    let options_ui = fields.get("options_ui");
    let options_ui = options_ui
        .map(|value| {
            value
                .as_object()
                .ok_or_else(|| ManifestError::InvalidField {
                    field: "options_ui",
                    reason: "not an object".into(),
                })
        })
        .transpose()?;
    let page = options_ui
        .and_then(|options| options.get("page"))
        .or_else(|| fields.get("options_page"));
    page.map(|value| {
        value
            .as_str()
            .ok_or_else(|| invalid("page is not a string"))
            .and_then(ResourcePath::parse)
    })
    .transpose()
}

/// `background` holds the service worker; the other ways to run a background (`page`, `scripts`) are reported and not
/// run. A worker given with them is still the one that runs, as in Chrome.
fn parse_background(
    value: Option<&serde_json::Value>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Option<BackgroundWorker>, ManifestError> {
    let invalid = |reason: &str| ManifestError::InvalidField {
        field: "background",
        reason: reason.into(),
    };
    let Some(value) = value else {
        return Ok(None);
    };
    let object = value.as_object().ok_or_else(|| invalid("not an object"))?;
    for key in ["page", "scripts"] {
        if object.contains_key(key) {
            diagnostics.push(Diagnostic {
                feature: format!("background.{key}"),
                detail: "background pages and scripts are not implemented; only a service worker runs",
            });
        }
    }
    let kind = match object.get("type") {
        None => WorkerKind::Classic,
        Some(value) => match value.as_str() {
            Some("classic") => WorkerKind::Classic,
            Some("module") => WorkerKind::Module,
            _ => return Err(invalid("`type` is not classic or module")),
        },
    };
    let Some(script) = object.get("service_worker") else {
        return Ok(None);
    };
    let script = script
        .as_str()
        .ok_or_else(|| invalid("`service_worker` is not a string"))?;
    Ok(Some(BackgroundWorker {
        script: ResourcePath::parse(script)?,
        kind,
    }))
}

/// Manifest V3 takes `{ "extension_pages": "...", "sandbox": "..." }`; the V2 string form is refused.
/// Sandboxed pages are not implemented, so their policy is reported and not kept.
fn parse_csp(
    value: Option<&serde_json::Value>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<ContentSecurityPolicy, ManifestError> {
    let invalid = |reason: &str| ManifestError::InvalidField {
        field: "content_security_policy",
        reason: reason.into(),
    };
    let Some(value) = value else {
        return Ok(ContentSecurityPolicy::default());
    };
    let object = value
        .as_object()
        .ok_or_else(|| invalid("Manifest V3 takes an object with `extension_pages`"))?;
    if object.contains_key("sandbox") {
        diagnostics.push(Diagnostic {
            feature: "content_security_policy.sandbox".into(),
            detail: "sandboxed extension pages are not implemented",
        });
    }
    match object.get("extension_pages") {
        None => Ok(ContentSecurityPolicy::default()),
        Some(serde_json::Value::String(text)) => ContentSecurityPolicy::parse(text),
        Some(_) => Err(invalid("`extension_pages` must be a string")),
    }
}

fn required_text(value: Option<String>, field: &'static str) -> Result<String, ManifestError> {
    match value {
        None => Err(ManifestError::MissingField(field)),
        Some(text) if text.trim().is_empty() => Err(ManifestError::InvalidField {
            field,
            reason: "empty".into(),
        }),
        Some(text) => Ok(text),
    }
}

/// One to four dot-separated integers from 0 to 65535, without leading zeros.
fn validate_extension_version(version: &str) -> Result<(), ManifestError> {
    let parts: Vec<&str> = version.split('.').collect();
    let valid = (1..=4).contains(&parts.len())
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
                && part.parse::<u32>().is_ok_and(|number| number <= 65535)
        });
    if valid {
        Ok(())
    } else {
        Err(ManifestError::InvalidField {
            field: "version",
            reason: format!("{version:?} is not one to four integers from 0 to 65535"),
        })
    }
}

fn parse_permissions(names: &[String]) -> Result<Vec<ApiPermission>, ManifestError> {
    names
        .iter()
        .map(|name| ApiPermission::parse(name))
        .collect()
}

fn validate_content_script(
    script: RawContentScript,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<ContentScript, ManifestError> {
    // MAIN would run the script in the page's own JavaScript world, which is ordinary page script
    // injection; it is refused rather than approximated. ISOLATED is the default.
    match script.world.as_deref() {
        None | Some("ISOLATED") => {}
        Some("MAIN") => {
            return Err(ManifestError::Unsupported(
                "content scripts in the page's own world (`world: MAIN`)".into(),
            ));
        }
        Some(other) => {
            return Err(ManifestError::InvalidField {
                field: "content_scripts.world",
                reason: format!("{other:?} is not ISOLATED or MAIN"),
            });
        }
    }

    if script.matches.is_empty() {
        return Err(ManifestError::InvalidField {
            field: "content_scripts.matches",
            reason: "a content script needs at least one match pattern".into(),
        });
    }
    if script.js.is_empty() && script.css.is_empty() {
        return Err(ManifestError::InvalidField {
            field: "content_scripts",
            reason: "a content script needs `js` or `css`".into(),
        });
    }
    if !script.css.is_empty() {
        diagnostics.push(Diagnostic {
            feature: "content_scripts.css".into(),
            detail: "injected stylesheets are not implemented; the scripts still run",
        });
    }
    if script.match_about_blank {
        diagnostics.push(Diagnostic {
            feature: "content_scripts.match_about_blank".into(),
            detail: "about:blank frames are never injected",
        });
    }

    Ok(ContentScript {
        matches: MatchPatternSet::parse(&script.matches)?,
        exclude_matches: MatchPatternSet::parse(&script.exclude_matches)?,
        js: script
            .js
            .iter()
            .map(|path| ResourcePath::parse(path))
            .collect::<Result<_, _>>()?,
        run_at: script.run_at,
        all_frames: script.all_frames,
        match_about_blank: false,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(value: serde_json::Value) -> Result<Manifest, ManifestError> {
        Manifest::parse(&value.to_string())
    }

    fn minimal() -> serde_json::Value {
        json!({ "manifest_version": 3, "name": "Test", "version": "1.0" })
    }

    fn with(extra: serde_json::Value) -> serde_json::Value {
        let mut manifest = minimal();
        manifest
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        manifest
    }

    #[test]
    fn a_minimal_manifest_parses() {
        let manifest = parse(minimal()).unwrap();
        assert_eq!(manifest.name, "Test");
        assert_eq!(manifest.version, ManifestVersion::V3);
        assert!(manifest.content_scripts.is_empty());
        assert!(manifest.diagnostics.is_empty());
        assert!(manifest.requested_hosts().is_empty());
    }

    #[test]
    fn other_manifest_versions_and_missing_fields_are_refused() {
        assert_eq!(
            parse(json!({ "manifest_version": 2, "name": "a", "version": "1" })),
            Err(ManifestError::UnsupportedManifestVersion(2))
        );
        assert_eq!(
            parse(json!({ "name": "a", "version": "1" })),
            Err(ManifestError::MissingField("manifest_version"))
        );
        assert_eq!(
            parse(json!({ "manifest_version": 3, "version": "1" })),
            Err(ManifestError::MissingField("name"))
        );
        assert!(Manifest::parse("not json").is_err());
        assert!(Manifest::parse("[]").is_err());
    }

    #[test]
    fn versions_follow_the_extension_version_grammar() {
        for good in ["1", "1.0", "1.2.3", "1.2.3.4", "0.0.1", "65535"] {
            assert!(
                parse(with(json!({ "version": good }))).is_ok(),
                "{good} should be accepted"
            );
        }
        for bad in [
            "",
            "1.2.3.4.5",
            "01",
            "1.",
            ".1",
            "1.a",
            "65536",
            "-1",
            "1 .0",
        ] {
            assert!(
                parse(with(json!({ "version": bad }))).is_err(),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn unknown_permissions_fail_the_load_and_unsupported_ones_are_kept() {
        assert_eq!(
            parse(with(json!({ "permissions": ["storage", "madeUp"] }))),
            Err(ManifestError::UnknownPermission("madeUp".into()))
        );
        let manifest = parse(with(json!({ "permissions": ["storage"] }))).unwrap();
        assert!(manifest.permissions[0].is_supported());
        let manifest = parse(with(json!({ "permissions": ["bookmarks"] }))).unwrap();
        assert!(!manifest.permissions[0].is_supported());
        assert!(parse(with(json!({ "optional_permissions": ["nope"] }))).is_err());
    }

    #[test]
    fn content_scripts_are_validated_and_defaults_apply() {
        let manifest = parse(with(json!({
            "content_scripts": [{ "matches": ["https://a.test/*"], "js": ["a.js"] }]
        })))
        .unwrap();
        let script = &manifest.content_scripts[0];
        assert_eq!(script.run_at, RunAt::DocumentIdle);
        assert!(!script.all_frames);
        assert_eq!(script.js[0].as_str(), "a.js");
        assert!(script.matches_url(&url::Url::parse("https://a.test/x").unwrap()));
        assert!(!script.matches_url(&url::Url::parse("https://b.test/x").unwrap()));
    }

    #[test]
    fn exclude_matches_win() {
        let manifest = parse(with(json!({
            "content_scripts": [{
                "matches": ["https://a.test/*"],
                "exclude_matches": ["https://a.test/private/*"],
                "js": ["a.js"]
            }]
        })))
        .unwrap();
        let script = &manifest.content_scripts[0];
        assert!(script.matches_url(&url::Url::parse("https://a.test/public").unwrap()));
        assert!(!script.matches_url(&url::Url::parse("https://a.test/private/x").unwrap()));
    }

    #[test]
    fn main_world_content_scripts_are_refused() {
        let result = parse(with(json!({
            "content_scripts": [{ "matches": ["https://a.test/*"], "js": ["a.js"], "world": "MAIN" }]
        })));
        assert!(matches!(result, Err(ManifestError::Unsupported(_))));
        let result = parse(with(json!({
            "content_scripts": [{ "matches": ["https://a.test/*"], "js": ["a.js"], "world": "OTHER" }]
        })));
        assert!(matches!(result, Err(ManifestError::InvalidField { .. })));
        assert!(
            parse(with(json!({
                "content_scripts": [{ "matches": ["https://a.test/*"], "js": ["a.js"], "world": "ISOLATED" }]
            })))
            .is_ok()
        );
    }

    #[test]
    fn malformed_content_scripts_are_refused() {
        for script in [
            json!({ "js": ["a.js"] }),
            json!({ "matches": [], "js": ["a.js"] }),
            json!({ "matches": ["https://a.test/*"] }),
            json!({ "matches": ["https://a.test/*"], "js": ["../a.js"] }),
            json!({ "matches": ["https://a.test"], "js": ["a.js"] }),
            json!({ "matches": ["https://a.test/*"], "js": ["a.js"], "run_at": "later" }),
        ] {
            assert!(
                parse(with(json!({ "content_scripts": [script] }))).is_err(),
                "should be refused"
            );
        }
    }

    #[test]
    fn unsupported_features_are_reported_not_silently_dropped() {
        let manifest = parse(with(json!({
            "background": { "service_worker": "sw.js" },
            "action": { "default_popup": "popup.html", "default_icon": { "16": "icon16.png", "32": "icon32.png" } },
            "content_scripts": [{
                "matches": ["https://a.test/*"], "js": ["a.js"], "css": ["a.css"],
                "match_about_blank": true
            }]
        })))
        .unwrap();
        let features: Vec<&str> = manifest
            .diagnostics
            .iter()
            .map(|d| d.feature.as_str())
            .collect();
        assert!(!features.contains(&"action"));
        assert_eq!(
            manifest
                .action
                .as_ref()
                .and_then(|action| action.popup.as_ref())
                .map(ResourcePath::as_str),
            Some("popup.html")
        );
        assert_eq!(manifest.action.as_ref().unwrap().icons.len(), 2);
        assert!(features.contains(&"content_scripts.css"));
        assert!(features.contains(&"content_scripts.match_about_blank"));
        assert!(!manifest.content_scripts[0].match_about_blank);
    }

    #[test]
    fn manifest_and_action_icons_accept_string_or_sized_map_and_refuse_bad_paths() {
        let manifest = parse(with(json!({
            "icons": { "16": "icons/16.png", "48": "icons/48.png" },
            "action": { "default_icon": "icons/action.png" }
        })))
        .unwrap();
        assert_eq!(manifest.icons.len(), 2);
        assert_eq!(
            manifest.action.unwrap().icons[&0].as_str(),
            "icons/action.png"
        );
        let empty_action_icons = parse(with(json!({ "action": { "default_icon": {} } }))).unwrap();
        assert!(empty_action_icons.action.unwrap().icons.is_empty());
        for icons in [
            json!({ "0": "icon.png" }),
            json!({ "sixteen": "icon.png" }),
            json!("../icon.png"),
        ] {
            assert!(parse(with(json!({ "action": { "default_icon": icons } }))).is_err());
        }
    }

    #[test]
    fn a_background_service_worker_is_read() {
        let manifest = parse(with(json!({
            "background": { "service_worker": "js/sw.js", "type": "module" }
        })))
        .unwrap();
        let worker = manifest.background.unwrap();
        assert_eq!(worker.script.as_str(), "js/sw.js");
        assert_eq!(worker.kind, WorkerKind::Module);
        assert!(manifest.diagnostics.is_empty());

        let classic = parse(with(json!({ "background": { "service_worker": "sw.js" } }))).unwrap();
        assert_eq!(classic.background.unwrap().kind, WorkerKind::Classic);
        assert!(parse(minimal()).unwrap().background.is_none());
    }

    #[test]
    fn a_bad_background_is_refused_and_other_backgrounds_are_reported() {
        for background in [
            json!("sw.js"),
            json!({ "service_worker": 3 }),
            json!({ "service_worker": "../sw.js" }),
            json!({ "service_worker": "https://a.test/sw.js" }),
            json!({ "service_worker": "sw.js", "type": "esm" }),
            json!({ "service_worker": "sw.js", "type": 3 }),
            json!({ "service_worker": "sw.js", "type": null }),
        ] {
            assert!(
                parse(with(json!({ "background": background }))).is_err(),
                "should be refused"
            );
        }
        let manifest = parse(with(json!({ "background": { "scripts": ["a.js"] } }))).unwrap();
        assert!(manifest.background.is_none());
        assert_eq!(manifest.diagnostics[0].feature, "background.scripts");
    }

    #[test]
    fn pages_get_the_default_policy_and_no_web_accessible_resources() {
        let manifest = parse(minimal()).unwrap();
        assert_eq!(
            manifest.extension_pages_csp.as_str(),
            crate::DEFAULT_EXTENSION_PAGES
        );
        assert!(manifest.web_accessible_resources.is_empty());
    }

    #[test]
    fn extension_pages_policy_and_web_accessible_resources_are_read() {
        let manifest = parse(with(json!({
            "content_security_policy": {
                "extension_pages": "script-src 'self' 'wasm-unsafe-eval'; object-src 'self'",
                "sandbox": "sandbox allow-scripts; script-src 'self'"
            },
            "web_accessible_resources": [{ "resources": ["a.png"], "matches": ["https://a.test/*"] }]
        })))
        .unwrap();
        assert!(
            manifest
                .extension_pages_csp
                .as_str()
                .contains("wasm-unsafe-eval")
        );
        assert!(!manifest.web_accessible_resources.is_empty());
        assert!(
            manifest
                .diagnostics
                .iter()
                .any(|d| d.feature == "content_security_policy.sandbox")
        );
    }

    #[test]
    fn a_policy_below_the_floor_or_in_the_old_shape_fails_the_load() {
        for bad in [
            json!("script-src 'self'"),
            json!({ "extension_pages": "script-src 'self' 'unsafe-eval'" }),
            json!({ "extension_pages": "script-src https://cdn.test" }),
            json!({ "extension_pages": 3 }),
        ] {
            assert!(
                parse(with(json!({ "content_security_policy": bad }))).is_err(),
                "{bad} should be refused"
            );
        }
        assert!(parse(with(json!({ "web_accessible_resources": ["a.png"] }))).is_err());
    }

    #[test]
    fn requested_hosts_gather_host_permissions_and_script_matches_but_not_optional_ones() {
        let manifest = parse(with(json!({
            "host_permissions": ["https://h.test/*"],
            "optional_host_permissions": ["https://o.test/*"],
            "content_scripts": [{ "matches": ["https://c.test/*"], "js": ["a.js"] }]
        })))
        .unwrap();
        let hosts: Vec<String> = manifest
            .requested_hosts()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(hosts, ["https://h.test/*", "https://c.test/*"]);
    }

    #[test]
    fn a_manifest_key_fixes_the_id() {
        let manifest = parse(with(json!({ "key": "AQIDBA==" }))).unwrap();
        assert_eq!(
            manifest.key_id().unwrap().unwrap(),
            ExtensionId::from_public_key(&[1, 2, 3, 4])
        );
        let bad = parse(with(json!({ "key": "%%%" }))).unwrap();
        assert!(bad.key_id().is_err());
        assert_eq!(parse(minimal()).unwrap().key_id().unwrap(), None);
    }

    #[test]
    fn split_incognito_is_refused() {
        assert!(parse(with(json!({ "incognito": "split" }))).is_err());
        assert!(parse(with(json!({ "incognito": "not_allowed" }))).is_ok());
    }
}
