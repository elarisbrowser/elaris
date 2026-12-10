// SPDX-License-Identifier: GPL-3.0-only

//! Serving files of an extension package to a document, and deciding whether it may have them.
//!
//! This is the policy behind `chrome-extension://<id>/<path>`. The web engine asks for a URL on
//! behalf of a document; the browser process answers here, from the registry, after checking
//!
//! 1. the URL names a well-formed ID, or a dynamic host that currently stands for an extension (`use_dynamic_url`),
//!    and a clean package path. A dynamic host is resolved to the permanent ID here, before anything else looks at
//!    the extension, so it can never become a grant, a storage key or an origin;
//! 2. the extension is installed and enabled, so a disable or removal stops loads that were already
//!    on their way;
//! 3. the requesting document may see it: any extension page and the user's own navigations may load
//!    the whole package, a website or another extension only what `web_accessible_resources` lists,
//!    and nobody in a private window unless the extension has been allowed there;
//! 4. the package itself agrees ([`ExtensionPackage::read`] resolves symlinks, insists on a regular
//!    file under the canonical root, and for a managed install checks the bytes against the digest).
//!
//! The renderer is never trusted to say who is asking. The engine hands this module the initiator
//! origin the *browser process* knows for the document, and that is all it is given.

use elaris_webext_manifest::{Addressing, ExtensionId, Requester, ResourcePath};
use thiserror::Error;
use url::Url;

use crate::dynamic_url;
use crate::error::ExtensionError;
use crate::registry::{Generation, Registry};

/// The URL scheme of extension pages and resources.
pub const SCHEME: &str = "chrome-extension";

/// Who is asking, as the browser process knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Initiator<'a> {
    /// The user, or browser UI: a typed URL, a bookmark, a link opened from the toolbar.
    Browser,
    /// A document with this serialized origin (`https://a.test`, `chrome-extension://<id>`, `null`).
    Origin(&'a str),
}

/// One request for a package file.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The full URL as the engine parsed it. A query and fragment are ignored.
    pub url: &'a str,
    pub initiator: Initiator<'a>,
    /// Whether the document being loaded into belongs to a private window.
    pub private: bool,
}

/// Why a request was refused. The engine is told only that it failed; the reason is for logs and
/// tests, so a website cannot use the answer to learn which extensions are installed.
#[derive(Debug, Error)]
pub enum Refusal {
    #[error("not a well-formed extension URL")]
    BadUrl,
    #[error("no such extension is installed and enabled")]
    Unavailable,
    #[error("not allowed in a private window")]
    PrivateWindow,
    #[error("the initiator may not load this resource")]
    NotAccessible,
    #[error(
        "a document is never made at a dynamic host; its permanent URL is the one to navigate to"
    )]
    DynamicDocument,
    #[error("the package refused the read: {0}")]
    Package(#[from] ExtensionError),
}

/// A file ready to hand to the engine as a response.
#[derive(Debug, PartialEq, Eq)]
pub struct Resource {
    pub extension: ExtensionId,
    /// The generation the extension had when this was served, so the engine can drop a response that
    /// arrives after a revocation.
    pub generation: Generation,
    pub mime_type: &'static str,
    pub body: Vec<u8>,
    /// The policy to enforce on a document made from this response. Set for HTML and SVG, which can
    /// become documents; the engine's own CSP implementation enforces it.
    pub content_security_policy: Option<String>,
}

impl Resource {
    /// The response headers, always including `nosniff` so the type chosen here is the type used.
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("Content-Type", self.mime_type.to_owned()),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("Cache-Control", "no-store".to_owned()),
        ];
        if let Some(policy) = &self.content_security_policy {
            headers.push(("Content-Security-Policy", policy.clone()));
        }
        headers
    }
}

/// The host of an extension URL, before it is resolved to an extension.
enum Host {
    Permanent(ExtensionId),
    Dynamic(String),
}

/// An extension URL taken apart. Everything the package is asked for goes through here first.
struct Target {
    host: Host,
    path: ResourcePath,
}

fn parse_target(url: &str) -> Result<Target, Refusal> {
    let url = Url::parse(url).map_err(|_| Refusal::BadUrl)?;
    if url.scheme() != SCHEME || url.port().is_some() || !url.username().is_empty() {
        return Err(Refusal::BadUrl);
    }
    let host = url.host_str().ok_or(Refusal::BadUrl)?;
    let host = match ExtensionId::parse(host) {
        Ok(id) => Host::Permanent(id),
        Err(_) if dynamic_url::is_well_formed(host) => Host::Dynamic(host.to_owned()),
        Err(_) => return Err(Refusal::BadUrl),
    };
    // The URL parser has already folded `.` and `..` segments, including percent-encoded ones, so
    // `chrome-extension://id/../x` reaches here as `/x`. What is left is decoded once and then held
    // to the same rules as a manifest path, which refuse anything that still looks like traversal.
    let decoded = percent_decode(url.path()).ok_or(Refusal::BadUrl)?;
    let path = if decoded == "/" {
        // The root has no file of its own.
        return Err(Refusal::BadUrl);
    } else {
        ResourcePath::parse(&decoded).map_err(|_| Refusal::BadUrl)?
    };
    Ok(Target { host, path })
}

/// Decodes `%XX` once. Returns `None` for a malformed escape or bytes that are not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = bytes.get(index + 1..index + 3)?;
            let value = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// How the document asking relates to the extension it asks.
enum Relation {
    Own,
    Website(Url),
    Extension(ExtensionId),
}

fn relate(initiator: Initiator<'_>, target: &ExtensionId) -> Result<Relation, Refusal> {
    let Initiator::Origin(origin) = initiator else {
        return Ok(Relation::Own);
    };
    // An opaque origin (`null`) is a sandboxed or data: document, which has no standing to ask.
    let url = Url::parse(origin).map_err(|_| Refusal::NotAccessible)?;
    match url.scheme() {
        SCHEME => {
            let id = url
                .host_str()
                .and_then(|host| ExtensionId::parse(host).ok())
                .ok_or(Refusal::NotAccessible)?;
            Ok(if &id == target {
                Relation::Own
            } else {
                Relation::Extension(id)
            })
        }
        "http" | "https" | "file" => Ok(Relation::Website(url)),
        _ => Err(Refusal::NotAccessible),
    }
}

impl Registry {
    /// What `runtime.getURL(path)` returns for an extension: the dynamic host for a resource listed with
    /// `use_dynamic_url`, the permanent ID for anything else. `None` for an extension that is not installed and
    /// enabled, or a path that is not a package path. Like Chromium it does not check that the file exists.
    pub fn resource_url(&self, id: &ExtensionId, path: &str) -> Option<String> {
        let extension = self.get(id).filter(|extension| extension.is_enabled())?;
        let path = ResourcePath::parse(path.strip_prefix('/').unwrap_or(path)).ok()?;
        let host = if extension
            .manifest()
            .web_accessible_resources
            .is_dynamic(&path)
        {
            extension.dynamic_host()
        } else {
            id.as_str()
        };
        Some(format!("{SCHEME}://{host}/{}", path.as_str()))
    }

    /// The permanent form of an extension URL: a dynamic host is replaced by the ID it currently stands for. Anything
    /// else, including a stale dynamic host, comes back as `None`. For the navigation layer, so a document is only
    /// ever made at the extension's own origin.
    pub fn permanent_url(&self, url: &str) -> Option<String> {
        let mut parsed = Url::parse(url).ok()?;
        if parsed.scheme() != SCHEME {
            return None;
        }
        let id = self
            .find_by_dynamic_host(parsed.host_str()?)?
            .id()
            .as_str()
            .to_owned();
        parsed.set_host(Some(&id)).ok()?;
        Some(parsed.into())
    }

    /// Answers a request for a package file, or says why not.
    pub fn load_resource(&self, request: Request<'_>) -> Result<Resource, Refusal> {
        let target = parse_target(request.url)?;
        let (extension, addressing) = match &target.host {
            Host::Permanent(id) => (self.get(id), Addressing::Permanent),
            Host::Dynamic(host) => (self.find_by_dynamic_host(host), Addressing::Dynamic),
        };
        let extension = extension
            .filter(|extension| extension.is_enabled())
            .ok_or(Refusal::Unavailable)?;
        // From here on only the permanent ID is used.
        let id = extension.id();
        if request.private && !extension.grants().allows_private_browsing() {
            return Err(Refusal::PrivateWindow);
        }

        let relation = relate(request.initiator, id)?;
        let requester = match &relation {
            Relation::Own => Requester::Own,
            Relation::Website(page) => Requester::Website(page),
            Relation::Extension(id) => Requester::Extension(id),
        };
        if !extension.manifest().web_accessible_resources.allows(
            &target.path,
            &requester,
            addressing,
        ) {
            return Err(Refusal::NotAccessible);
        }

        let body = extension.package().read(&target.path)?;
        let mime_type = mime_type_of(&target.path);
        let is_document = matches!(mime_type, MIME_HTML | MIME_SVG);
        // The engine takes a document's origin from its URL, so a document at a dynamic host would have an origin
        // that is not the extension's. Chromium navigates to the permanent URL instead; until the engine does too,
        // such a document is refused rather than made with the wrong identity.
        if is_document && addressing == Addressing::Dynamic {
            return Err(Refusal::DynamicDocument);
        }
        Ok(Resource {
            extension: id.clone(),
            generation: extension.generation(),
            mime_type,
            body,
            content_security_policy: is_document
                .then(|| extension.manifest().extension_pages_csp.header_value()),
        })
    }
}

const MIME_HTML: &str = "text/html; charset=utf-8";
const MIME_SVG: &str = "image/svg+xml";

/// The type a file is served as, from its extension and nothing else. Unknown types are plain
/// bytes, which no engine will run or render.
fn mime_type_of(path: &ResourcePath) -> &'static str {
    let name = path.segments().last().unwrap_or_default();
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => MIME_HTML,
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => MIME_SVG,
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::grants::GrantPolicy;

    const PAGE_SITE: &str = "https://example.com";

    fn write(root: &Path, name: &str, contents: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// An enabled extension with one public file and some private ones.
    fn fixture(extra_manifest: &str) -> (tempfile::TempDir, Registry, ExtensionId) {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "manifest.json",
            &format!(
                r#"{{"manifest_version":3,"name":"T","version":"1",
                "web_accessible_resources":[{{"resources":["public/*"],"matches":["{PAGE_SITE}/*"]}}]{extra_manifest}}}"#
            ),
        );
        write(dir.path(), "page.html", "<p>private page</p>");
        write(dir.path(), "app.js", "export const x = 1;");
        write(dir.path(), "public/logo.png", "png bytes");
        write(dir.path(), "public/open.html", "<p>open page</p>");
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(dir.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        (dir, registry, id)
    }

    fn url(id: &ExtensionId, path: &str) -> String {
        format!("{SCHEME}://{id}{path}", id = id.as_str())
    }

    fn load(
        registry: &Registry,
        url: &str,
        initiator: Initiator<'_>,
        private: bool,
    ) -> Result<Resource, Refusal> {
        registry.load_resource(Request {
            url,
            initiator,
            private,
        })
    }

    #[test]
    fn the_extensions_own_pages_and_the_browser_load_any_file() {
        let (_dir, registry, id) = fixture("");
        let own = format!("{SCHEME}://{}", id.as_str());
        for initiator in [Initiator::Browser, Initiator::Origin(&own)] {
            let page = load(&registry, &url(&id, "/page.html"), initiator, false).unwrap();
            assert_eq!(page.body, b"<p>private page</p>");
            assert_eq!(page.mime_type, MIME_HTML);
            let script = load(&registry, &url(&id, "/app.js?v=2#top"), initiator, false).unwrap();
            assert_eq!(script.mime_type, "text/javascript; charset=utf-8");
            assert!(script.content_security_policy.is_none());
        }
    }

    #[test]
    fn documents_carry_the_extension_pages_policy() {
        let (_dir, registry, id) = fixture("");
        let page = load(
            &registry,
            &url(&id, "/page.html"),
            Initiator::Browser,
            false,
        )
        .unwrap();
        let policy = page.content_security_policy.clone().unwrap();
        assert!(policy.contains("script-src 'self'"));
        assert!(
            page.headers()
                .contains(&("X-Content-Type-Options", "nosniff".to_owned()))
        );
    }

    #[test]
    fn websites_reach_only_what_is_exposed_to_their_origin() {
        let (_dir, registry, id) = fixture("");
        let site = Initiator::Origin(PAGE_SITE);
        assert!(load(&registry, &url(&id, "/public/logo.png"), site, false).is_ok());
        assert!(load(&registry, &url(&id, "/public/open.html"), site, false).is_ok());
        for private in ["/page.html", "/app.js", "/manifest.json"] {
            assert!(matches!(
                load(&registry, &url(&id, private), site, false),
                Err(Refusal::NotAccessible)
            ));
        }
        // The same file, from a site the entry does not name, or from an opaque origin.
        for other in ["https://evil.test", "http://example.com", "null", "data:,x"] {
            assert!(
                load(
                    &registry,
                    &url(&id, "/public/logo.png"),
                    Initiator::Origin(other),
                    false
                )
                .is_err(),
                "{other} should be refused"
            );
        }
    }

    #[test]
    fn another_extension_is_a_stranger_unless_named() {
        let (_dir, registry, id) = fixture("");
        let stranger = format!("{SCHEME}://{}", "b".repeat(32));
        assert!(matches!(
            load(
                &registry,
                &url(&id, "/page.html"),
                Initiator::Origin(&stranger),
                false
            ),
            Err(Refusal::NotAccessible)
        ));
        // The entry names a website, not extensions, so extension ID `b…` has no access either.
        assert!(
            load(
                &registry,
                &url(&id, "/public/logo.png"),
                Initiator::Origin(&stranger),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn traversal_and_malformed_urls_never_reach_the_package() {
        let (dir, registry, id) = fixture("");
        write(
            dir.path().parent().unwrap(),
            "elaris-outside-secret.txt",
            "secret",
        );
        let id_text = id.as_str();
        for bad in [
            format!("{SCHEME}://{id_text}/"),
            format!("{SCHEME}://{id_text}"),
            format!("{SCHEME}://{id_text}/%2e%2e%2felaris-outside-secret.txt"),
            format!("{SCHEME}://{id_text}/public/%2e%2e%2f%2e%2e%2fmanifest.json"),
            format!("{SCHEME}://{id_text}/a%5c..%5cmanifest.json"),
            format!("{SCHEME}://{id_text}/page.html%00.png"),
            format!("{SCHEME}://{id_text}/%"),
            format!("{SCHEME}://{id_text}//page.html"),
            format!("{SCHEME}://{id_text}:80/page.html"),
            format!("{SCHEME}://user@{id_text}/page.html"),
            format!("{SCHEME}://{}/page.html", id_text.to_uppercase()),
            format!("{SCHEME}://short/page.html"),
            format!("https://{id_text}/page.html"),
            "chrome-extension:".to_owned(),
        ] {
            let result = load(&registry, &bad, Initiator::Browser, false);
            assert!(result.is_err(), "{bad} should be refused");
        }
        // Dot segments are folded by the URL parser, so this is just `/page.html`, inside the package.
        assert!(
            load(
                &registry,
                &url(&id, "/public/../page.html"),
                Initiator::Browser,
                false
            )
            .is_ok()
        );
        let _ = fs::remove_file(
            dir.path()
                .parent()
                .unwrap()
                .join("elaris-outside-secret.txt"),
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_package_is_not_followed() {
        let (dir, registry, id) = fixture("");
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "secret");
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            dir.path().join("public/leak.txt"),
        )
        .unwrap();
        let result = load(
            &registry,
            &url(&id, "/public/leak.txt"),
            Initiator::Origin(PAGE_SITE),
            false,
        );
        assert!(matches!(
            result,
            Err(Refusal::Package(ExtensionError::OutsideExtension(_)))
        ));
    }

    #[test]
    fn a_disabled_or_removed_extension_serves_nothing() {
        let (_dir, mut registry, id) = fixture("");
        let page = url(&id, "/page.html");
        assert!(load(&registry, &page, Initiator::Browser, false).is_ok());
        registry.set_enabled(&id, false).unwrap();
        assert!(matches!(
            load(&registry, &page, Initiator::Browser, false),
            Err(Refusal::Unavailable)
        ));
        registry.set_enabled(&id, true).unwrap();
        assert!(load(&registry, &page, Initiator::Browser, false).is_ok());
        registry.uninstall(&id).unwrap();
        assert!(matches!(
            load(&registry, &page, Initiator::Browser, false),
            Err(Refusal::Unavailable)
        ));
    }

    #[test]
    fn a_private_window_needs_the_private_grant() {
        let (_dir, mut registry, id) = fixture("");
        let page = url(&id, "/page.html");
        assert!(matches!(
            load(&registry, &page, Initiator::Browser, true),
            Err(Refusal::PrivateWindow)
        ));
        registry.set_private_browsing(&id, true).unwrap();
        assert!(load(&registry, &page, Initiator::Browser, true).is_ok());
        // Withdrawing it closes the window again.
        registry.set_private_browsing(&id, false).unwrap();
        assert!(load(&registry, &page, Initiator::Browser, true).is_err());
    }

    #[test]
    fn the_generation_moves_on_with_every_enable() {
        let (_dir, mut registry, id) = fixture("");
        let page = url(&id, "/page.html");
        let before = load(&registry, &page, Initiator::Browser, false)
            .unwrap()
            .generation;
        registry.set_enabled(&id, false).unwrap();
        registry.set_enabled(&id, true).unwrap();
        let after = load(&registry, &page, Initiator::Browser, false)
            .unwrap()
            .generation;
        assert!(after > before);
    }

    #[test]
    fn types_come_from_the_extension_and_unknown_ones_are_opaque() {
        let kind = |name: &str| mime_type_of(&ResourcePath::parse(name).unwrap());
        assert_eq!(kind("a/b.MJS"), "text/javascript; charset=utf-8");
        assert_eq!(kind("a.woff2"), "font/woff2");
        assert_eq!(kind("a.wasm"), "application/wasm");
        assert_eq!(kind("a.exe"), "application/octet-stream");
        assert_eq!(kind("noextension"), "application/octet-stream");
        assert_eq!(kind("dir.html/file"), "application/octet-stream");
    }

    /// An enabled extension with a dynamic entry, a permanent one and a private file, as in the Chromium probe
    /// (`tools/extension-compat/dynamic-url-probe`).
    fn dynamic_fixture() -> (tempfile::TempDir, Registry, ExtensionId) {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "manifest.json",
            &format!(
                r#"{{"manifest_version":3,"name":"D","version":"1","web_accessible_resources":[
                {{"resources":["dyn.js","dyn.html"],"matches":["{PAGE_SITE}/*"],"use_dynamic_url":true}},
                {{"resources":["static.js"],"matches":["{PAGE_SITE}/*"]}}]}}"#
            ),
        );
        for name in ["dyn.js", "dyn.html", "static.js", "private.js"] {
            write(dir.path(), name, "x");
        }
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(dir.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        (dir, registry, id)
    }

    fn dynamic(registry: &Registry, id: &ExtensionId, path: &str) -> String {
        let host = registry.get(id).unwrap().dynamic_host().to_owned();
        format!("{SCHEME}://{host}{path}")
    }

    fn served(result: Result<Resource, Refusal>) -> bool {
        result.is_ok()
    }

    #[test]
    fn get_url_names_dynamic_resources_by_the_dynamic_host_and_the_rest_by_id() {
        let (_dir, registry, id) = dynamic_fixture();
        let host = registry.get(&id).unwrap().dynamic_host().to_owned();
        assert_ne!(host, id.as_str());
        assert_eq!(
            registry.resource_url(&id, "dyn.js").unwrap(),
            format!("{SCHEME}://{host}/dyn.js")
        );
        assert_eq!(
            registry.resource_url(&id, "/dyn.js").unwrap(),
            format!("{SCHEME}://{host}/dyn.js")
        );
        for plain in ["static.js", "private.js", "missing.js"] {
            assert_eq!(
                registry.resource_url(&id, plain).unwrap(),
                format!("{SCHEME}://{}/{plain}", id.as_str())
            );
        }
        assert_eq!(registry.resource_url(&id, "../x"), None);
    }

    #[test]
    fn a_website_loads_a_dynamic_resource_by_the_dynamic_host_only() {
        let (_dir, registry, id) = dynamic_fixture();
        let site = Initiator::Origin(PAGE_SITE);
        // The probe's results for a web page: `dynViaGetURL` loaded, `dynViaRealId` blocked.
        assert!(served(load(
            &registry,
            &dynamic(&registry, &id, "/dyn.js"),
            site,
            false
        )));
        assert!(matches!(
            load(&registry, &url(&id, "/dyn.js"), site, false),
            Err(Refusal::NotAccessible)
        ));
        // `staticViaDynamicHost` loaded, `staticViaGetURL` loaded.
        assert!(served(load(
            &registry,
            &dynamic(&registry, &id, "/static.js"),
            site,
            false
        )));
        assert!(served(load(
            &registry,
            &url(&id, "/static.js"),
            site,
            false
        )));
        // `privViaDynamicHost` and `privViaRealId` blocked.
        assert!(matches!(
            load(
                &registry,
                &dynamic(&registry, &id, "/private.js"),
                site,
                false
            ),
            Err(Refusal::NotAccessible)
        ));
        assert!(matches!(
            load(&registry, &url(&id, "/private.js"), site, false),
            Err(Refusal::NotAccessible)
        ));
        // A site outside `matches` gets nothing by either name.
        let elsewhere = Initiator::Origin("https://evil.test");
        assert!(!served(load(
            &registry,
            &dynamic(&registry, &id, "/dyn.js"),
            elsewhere,
            false
        )));
    }

    #[test]
    fn the_extension_itself_loads_by_either_name_and_documents_stay_off_the_dynamic_host() {
        let (_dir, registry, id) = dynamic_fixture();
        let own = Initiator::Origin(&format!("{SCHEME}://{}", id.as_str()));
        assert!(served(load(
            &registry,
            &url(&id, "/private.js"),
            own,
            false
        )));
        assert!(served(load(
            &registry,
            &dynamic(&registry, &id, "/dyn.js"),
            own,
            false
        )));
        // The same HTML is served at the permanent URL and refused at the dynamic one, for everyone.
        assert!(served(load(&registry, &url(&id, "/dyn.html"), own, false)));
        for initiator in [own, Initiator::Browser, Initiator::Origin(PAGE_SITE)] {
            assert!(matches!(
                load(
                    &registry,
                    &dynamic(&registry, &id, "/dyn.html"),
                    initiator,
                    false
                ),
                Err(Refusal::DynamicDocument)
            ));
        }
    }

    #[test]
    fn a_dynamic_origin_has_no_standing_to_ask() {
        let (_dir, registry, id) = dynamic_fixture();
        let host = registry.get(&id).unwrap().dynamic_host().to_owned();
        let forged = format!("{SCHEME}://{host}");
        // A document that claims the dynamic host as its origin is not the extension.
        assert!(matches!(
            load(
                &registry,
                &url(&id, "/private.js"),
                Initiator::Origin(&forged),
                false
            ),
            Err(Refusal::NotAccessible)
        ));
    }

    #[test]
    fn the_dynamic_host_is_not_the_identity_and_changes_with_every_generation() {
        let (_dir, mut registry, id) = dynamic_fixture();
        let first = dynamic(&registry, &id, "/dyn.js");
        let site = Initiator::Origin(PAGE_SITE);
        assert!(served(load(&registry, &first, site, false)));

        // Reload is a disable then an enable: the old host stops standing for the extension, a new one does.
        registry.set_enabled(&id, false).unwrap();
        assert!(matches!(
            load(&registry, &first, site, false),
            Err(Refusal::Unavailable)
        ));
        registry.set_enabled(&id, true).unwrap();
        let second = dynamic(&registry, &id, "/dyn.js");
        assert_ne!(first, second);
        assert!(matches!(
            load(&registry, &first, site, false),
            Err(Refusal::Unavailable)
        ));
        assert!(served(load(&registry, &second, site, false)));
        // What identifies the extension did not move.
        assert_eq!(registry.get(&id).unwrap().id(), &id);
        assert_eq!(
            registry.resource_url(&id, "static.js").unwrap(),
            format!("{SCHEME}://{}/static.js", id.as_str())
        );

        // Withdrawing a grant advances the generation, so it renews the host too.
        registry.set_private_browsing(&id, true).unwrap();
        let before = registry.get(&id).unwrap().dynamic_host().to_owned();
        registry.set_private_browsing(&id, false).unwrap();
        assert_ne!(registry.get(&id).unwrap().dynamic_host(), before);
    }

    #[test]
    fn a_restart_gives_new_hosts_and_the_host_is_never_saved() {
        let (dir, registry, id) = dynamic_fixture();
        let before = registry.get(&id).unwrap().dynamic_host().to_owned();
        // A new registry is a new session: the same package gets another host, and the permanent ID is unchanged.
        let mut again = Registry::default();
        let same = again
            .install_unpacked(dir.path(), GrantPolicy::Nothing)
            .unwrap();
        again.set_enabled(&same, true).unwrap();
        assert_eq!(same, id);
        assert_ne!(again.get(&same).unwrap().dynamic_host(), before);
        assert!(again.find_by_dynamic_host(&before).is_none());
    }

    #[test]
    fn dynamic_hosts_do_not_stand_for_other_extensions_or_nothing() {
        let (_dir, registry, id) = dynamic_fixture();
        let site = Initiator::Origin(PAGE_SITE);
        for host in [
            "00000000-0000-4000-8000-000000000000",
            "not-a-uuid",
            &id.as_str().to_uppercase(),
        ] {
            let url = format!("{SCHEME}://{host}/dyn.js");
            assert!(!served(load(&registry, &url, site, false)), "{host}");
        }
    }

    #[test]
    fn permanent_url_canonicalises_only_a_current_dynamic_host() {
        let (_dir, mut registry, id) = dynamic_fixture();
        let by_dynamic = dynamic(&registry, &id, "/dyn.html?x=1#f");
        assert_eq!(
            registry.permanent_url(&by_dynamic).unwrap(),
            format!("{SCHEME}://{}/dyn.html?x=1#f", id.as_str())
        );
        assert_eq!(registry.permanent_url(&url(&id, "/dyn.html")), None);
        assert_eq!(registry.permanent_url("https://example.com/"), None);
        registry.set_enabled(&id, false).unwrap();
        assert_eq!(registry.permanent_url(&by_dynamic), None);
    }
}
