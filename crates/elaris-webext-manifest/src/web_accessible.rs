// SPDX-License-Identifier: GPL-3.0-only

//! `web_accessible_resources`: the only way a page that is not the extension's own can load a file
//! from its package.
//!
//! Each entry lists resource patterns and who may load them: websites matching `matches`, or the
//! extensions in `extension_ids`. Nothing is reachable by default. An entry that names nobody is
//! refused rather than read as "everyone", because that is the mistake this feature exists to
//! prevent.

use serde::Deserialize;
use url::Url;

use crate::error::ManifestError;
use crate::id::ExtensionId;
use crate::match_pattern::MatchPatternSet;
use crate::resource_path::ResourcePath;

/// Who is asking for a package file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requester<'a> {
    /// A document or script of the extension itself, or the browser acting on the user's behalf.
    /// Both may load any file of the package.
    Own,
    /// A page of a website. Only its origin counts; a path or query it reports is ignored.
    Website(&'a Url),
    /// A document of another extension.
    Extension(&'a ExtensionId),
}

/// The host a request names. Chromium gives a resource listed with `use_dynamic_url` an unguessable per-session host
/// as well as the extension's own, and lets web pages load it only by the dynamic one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addressing {
    /// The extension's permanent ID.
    Permanent,
    /// A per-session host that stands for the extension and is never its identity.
    Dynamic,
}

/// A resource pattern: literal text with `*` standing for any run of characters, `/` included.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ResourceGlob(String);

impl ResourceGlob {
    fn parse(text: &str) -> Result<Self, ManifestError> {
        let relative = text.strip_prefix('/').unwrap_or(text);
        // `*` alone and `dir/*` are the common spellings, so only the characters a `ResourcePath`
        // would refuse outright are rejected here; `..` is not special in a pattern because the
        // path it is compared with can never contain it.
        if relative.is_empty() || relative.contains(['\\', '\0', '?', '#', '%']) {
            return Err(ManifestError::InvalidField {
                field: "web_accessible_resources.resources",
                reason: format!("{text:?} is not a usable resource pattern"),
            });
        }
        Ok(Self(relative.to_owned()))
    }

    fn matches(&self, path: &ResourcePath) -> bool {
        glob_match(self.0.as_bytes(), path.as_str().as_bytes())
    }
}

/// Matches `*` as any run of bytes, iteratively so a hostile pattern cannot recurse deeply.
fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut resume: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            resume = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((star, matched)) = resume {
            resume = Some((star, matched + 1));
            p = star + 1;
            t = matched + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&byte| byte == b'*')
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExtensionAudience {
    None,
    Any,
    Only(Vec<ExtensionId>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    resources: Vec<ResourceGlob>,
    websites: MatchPatternSet,
    extensions: ExtensionAudience,
    /// `use_dynamic_url`: what the entry lists is addressed by a per-session host, not the permanent ID.
    dynamic: bool,
}

impl Entry {
    fn admits(&self, requester: &Requester<'_>) -> bool {
        match requester {
            Requester::Own => true,
            Requester::Website(page) => self.websites.matches(&origin_root(page)),
            Requester::Extension(id) => match &self.extensions {
                ExtensionAudience::None => false,
                ExtensionAudience::Any => true,
                ExtensionAudience::Only(ids) => ids.contains(id),
            },
        }
    }
}

/// The page's origin as a URL with no path, which is what `matches` is compared with: a pattern's
/// path says nothing about which page may ask.
fn origin_root(page: &Url) -> Url {
    let mut root = page.clone();
    root.set_path("/");
    root.set_query(None);
    root.set_fragment(None);
    let _ = root.set_username("");
    let _ = root.set_password(None);
    root
}

/// The manifest's `web_accessible_resources`, parsed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebAccessibleResources(Vec<Entry>);

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    resources: Vec<String>,
    #[serde(default)]
    matches: Vec<String>,
    #[serde(default)]
    extension_ids: Vec<String>,
    #[serde(default)]
    use_dynamic_url: bool,
}

/// Most entries and patterns a manifest may carry. A package that needs more is not one to guess about.
const MAX_ENTRIES: usize = 256;
const MAX_PATTERNS: usize = 4096;

impl WebAccessibleResources {
    /// Parses the manifest value. Manifest V3 takes a list of objects; the V2 list of strings is a
    /// different, weaker feature and is refused.
    pub(crate) fn parse(value: &serde_json::Value) -> Result<Self, ManifestError> {
        let invalid = |reason: String| ManifestError::InvalidField {
            field: "web_accessible_resources",
            reason,
        };
        let entries: Vec<RawEntry> = serde_json::from_value(value.clone())
            .map_err(|error| invalid(format!("expected a list of objects: {error}")))?;
        if entries.len() > MAX_ENTRIES
            || entries
                .iter()
                .map(|entry| entry.resources.len())
                .sum::<usize>()
                > MAX_PATTERNS
        {
            return Err(invalid("too many entries or patterns".into()));
        }

        let mut parsed = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.resources.is_empty() {
                return Err(invalid("an entry needs `resources`".into()));
            }
            if entry.matches.is_empty() && entry.extension_ids.is_empty() {
                return Err(invalid(
                    "an entry must name `matches` or `extension_ids`".into(),
                ));
            }
            let extensions = if entry.extension_ids.is_empty() {
                ExtensionAudience::None
            } else if entry.extension_ids.iter().any(|id| id == "*") {
                ExtensionAudience::Any
            } else {
                ExtensionAudience::Only(
                    entry
                        .extension_ids
                        .iter()
                        .map(|id| ExtensionId::parse(id))
                        .collect::<Result<_, _>>()?,
                )
            };
            parsed.push(Entry {
                resources: entry
                    .resources
                    .iter()
                    .map(|pattern| ResourceGlob::parse(pattern))
                    .collect::<Result<_, _>>()?,
                websites: MatchPatternSet::parse(&entry.matches)?,
                extensions,
                dynamic: entry.use_dynamic_url,
            });
        }
        Ok(Self(parsed))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `requester` may load `path` through the host `addressing`. The extension's own documents may load every
    /// file through either. Anyone else loads a file through the permanent ID only if an entry that is not dynamic lists
    /// it for them; the dynamic host serves whatever any entry lists for them, as Chromium's does.
    pub fn allows(
        &self,
        path: &ResourcePath,
        requester: &Requester<'_>,
        addressing: Addressing,
    ) -> bool {
        matches!(requester, Requester::Own)
            || self.0.iter().any(|entry| {
                (addressing == Addressing::Dynamic || !entry.dynamic)
                    && entry.admits(requester)
                    && entry.resources.iter().any(|glob| glob.matches(path))
            })
    }

    /// Whether `runtime.getURL(path)` names `path` by the dynamic host: it is listed by an entry with
    /// `use_dynamic_url`. A file listed by such an entry is dynamic even if another entry also lists it, so that the
    /// unguessable name is the one handed out.
    pub fn is_dynamic(&self, path: &ResourcePath) -> bool {
        self.0
            .iter()
            .any(|entry| entry.dynamic && entry.resources.iter().any(|glob| glob.matches(path)))
    }

    /// The patterns of the entries with `use_dynamic_url`, for a component that has to name URLs but does not decide
    /// access. Each is a path with `*` for any run of characters.
    pub fn dynamic_patterns(&self) -> Vec<&str> {
        self.0
            .iter()
            .filter(|entry| entry.dynamic)
            .flat_map(|entry| entry.resources.iter().map(|glob| glob.0.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn resources(value: serde_json::Value) -> WebAccessibleResources {
        WebAccessibleResources::parse(&value).unwrap()
    }

    fn path(text: &str) -> ResourcePath {
        ResourcePath::parse(text).unwrap()
    }

    fn site(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn nothing_is_reachable_by_a_website_unless_listed() {
        let none = WebAccessibleResources::default();
        assert!(none.is_empty());
        assert!(!none.allows(
            &path("a.js"),
            &Requester::Website(&site("https://a.test/")),
            Addressing::Permanent
        ));
        assert!(none.allows(&path("a.js"), &Requester::Own, Addressing::Permanent));
    }

    #[test]
    fn patterns_and_origins_both_have_to_match() {
        let wars = resources(json!([{
            "resources": ["public/*", "logo.png"],
            "matches": ["https://example.com/*"]
        }]));
        let example = site("https://example.com/some/page?x=1#y");
        assert!(wars.allows(
            &path("public/a/b.css"),
            &Requester::Website(&example),
            Addressing::Permanent
        ));
        assert!(wars.allows(
            &path("logo.png"),
            &Requester::Website(&example),
            Addressing::Permanent
        ));
        assert!(!wars.allows(
            &path("private.html"),
            &Requester::Website(&example),
            Addressing::Permanent
        ));
        assert!(!wars.allows(
            &path("public"),
            &Requester::Website(&example),
            Addressing::Permanent
        ));
        assert!(!wars.allows(
            &path("public/a.css"),
            &Requester::Website(&site("https://evil.test/")),
            Addressing::Permanent,
        ));
        // Another scheme or a sibling subdomain is another origin.
        assert!(!wars.allows(
            &path("logo.png"),
            &Requester::Website(&site("http://example.com/")),
            Addressing::Permanent,
        ));
        assert!(!wars.allows(
            &path("logo.png"),
            &Requester::Website(&site("https://www.example.com/")),
            Addressing::Permanent,
        ));
    }

    #[test]
    fn extensions_are_admitted_by_id_or_wildcard() {
        let friend = ExtensionId::parse(&"a".repeat(32)).unwrap();
        let stranger = ExtensionId::parse(&"b".repeat(32)).unwrap();
        let by_id =
            resources(json!([{ "resources": ["x.js"], "extension_ids": [friend.as_str()] }]));
        assert!(by_id.allows(
            &path("x.js"),
            &Requester::Extension(&friend),
            Addressing::Permanent
        ));
        assert!(!by_id.allows(
            &path("x.js"),
            &Requester::Extension(&stranger),
            Addressing::Permanent
        ));
        let anyone = resources(json!([{ "resources": ["x.js"], "extension_ids": ["*"] }]));
        assert!(anyone.allows(
            &path("x.js"),
            &Requester::Extension(&stranger),
            Addressing::Permanent
        ));
        // Naming extensions says nothing about websites.
        assert!(!anyone.allows(
            &path("x.js"),
            &Requester::Website(&site("https://a.test/")),
            Addressing::Permanent
        ));
    }

    #[test]
    fn unsafe_or_unsupported_entries_fail_the_load() {
        for bad in [
            json!(["a.js"]),
            json!([{ "resources": ["a.js"] }]),
            json!([{ "matches": ["https://a.test/*"] }]),
            json!([{ "resources": [], "matches": ["https://a.test/*"] }]),
            json!([{ "resources": ["a%2e.js"], "matches": ["https://a.test/*"] }]),
            json!([{ "resources": ["a.js"], "matches": ["not a pattern"] }]),
            json!([{ "resources": ["a.js"], "extension_ids": ["short"] }]),
            json!({ "resources": ["a.js"] }),
        ] {
            assert!(
                WebAccessibleResources::parse(&bad).is_err(),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn globs_do_not_backtrack_badly() {
        let pattern = format!("{}b", "a*".repeat(200));
        let text = "a".repeat(5000);
        assert!(!glob_match(pattern.as_bytes(), text.as_bytes()));
        assert!(glob_match(b"*", b"anything/at/all"));
        assert!(glob_match(b"a*c", b"abbbc"));
        assert!(!glob_match(b"a*c", b"abbbd"));
    }

    #[test]
    fn dynamic_entries_are_reachable_by_websites_only_through_the_dynamic_host() {
        use Addressing::{Dynamic, Permanent};
        let wars = resources(json!([
            { "resources": ["dyn/*"], "matches": ["https://a.test/*"], "use_dynamic_url": true },
            { "resources": ["plain.js"], "matches": ["https://a.test/*"] }
        ]));
        let a = site("https://a.test/");
        let web = Requester::Website(&a);
        // What the page may load, by the name Chromium gives it.
        assert!(wars.allows(&path("dyn/x.js"), &web, Dynamic));
        assert!(!wars.allows(&path("dyn/x.js"), &web, Permanent));
        assert!(wars.allows(&path("plain.js"), &web, Permanent));
        // The dynamic host also serves what an ordinary entry lists (Chromium 159 loaded `static.js` through it).
        assert!(wars.allows(&path("plain.js"), &web, Dynamic));
        // It never serves what no entry lists, and only the audience of the entry that lists it.
        assert!(!wars.allows(&path("secret.js"), &web, Dynamic));
        let other = site("https://b.test/");
        assert!(!wars.allows(&path("dyn/x.js"), &Requester::Website(&other), Dynamic));
        // The extension's own documents load anything by either name.
        assert!(wars.allows(&path("secret.js"), &Requester::Own, Permanent));
        assert!(wars.allows(&path("dyn/x.js"), &Requester::Own, Dynamic));
    }

    #[test]
    fn a_file_listed_by_both_kinds_of_entry_is_named_dynamically_but_stays_reachable_by_id() {
        let wars = resources(json!([
            { "resources": ["a.js"], "matches": ["https://a.test/*"], "use_dynamic_url": true },
            { "resources": ["a.js"], "matches": ["https://a.test/*"] }
        ]));
        assert!(wars.is_dynamic(&path("a.js")));
        let a = site("https://a.test/");
        assert!(wars.allows(
            &path("a.js"),
            &Requester::Website(&a),
            Addressing::Permanent
        ));
    }

    #[test]
    fn dynamic_naming_follows_the_entries_and_lists_their_patterns() {
        let wars = resources(json!([
            { "resources": ["dyn/*", "x.png"], "matches": ["<all_urls>"], "use_dynamic_url": true },
            { "resources": ["plain.js"], "matches": ["<all_urls>"], "use_dynamic_url": false }
        ]));
        assert!(wars.is_dynamic(&path("dyn/a/b.js")));
        assert!(wars.is_dynamic(&path("x.png")));
        assert!(!wars.is_dynamic(&path("plain.js")));
        assert!(!wars.is_dynamic(&path("unlisted.js")));
        assert_eq!(wars.dynamic_patterns(), ["dyn/*", "x.png"]);
        assert!(
            WebAccessibleResources::default()
                .dynamic_patterns()
                .is_empty()
        );
    }

    #[test]
    fn use_dynamic_url_must_be_a_boolean() {
        for bad in [json!("true"), json!(1), json!(null)] {
            let value = json!([{ "resources": ["a.js"], "matches": ["<all_urls>"], "use_dynamic_url": bad }]);
            assert!(WebAccessibleResources::parse(&value).is_err(), "{bad}");
        }
    }
}
