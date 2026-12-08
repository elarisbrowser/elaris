// SPDX-License-Identifier: GPL-3.0-only

//! Match patterns, the syntax extensions use to name the pages they may touch.
//!
//! `<scheme>://<host><path>`, or `<all_urls>`. The scheme is `http`, `https`, `file` or `*` (which
//! means `http` or `https`). The host is `*`, `*.example.com` or a literal host, optionally with a
//! port; without one, any port matches. The path may contain `*`, which matches any run of
//! characters. Patterns are the permission gate for content scripts, so anything unusual is refused
//! rather than interpreted.

use std::fmt;

use url::{Host, Url};

use crate::error::ManifestError;

#[derive(Clone, Debug, PartialEq, Eq)]
enum SchemePattern {
    /// `*`: http or https.
    WebSchemes,
    Exact(Scheme),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Http,
    Https,
    File,
}

impl Scheme {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    fn of(url: &Url) -> Option<Self> {
        Self::parse(url.scheme())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostPattern {
    Any,
    /// `*.example.com`: the domain itself and every subdomain.
    Subdomains(String),
    Exact(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Port {
    Any,
    Exact(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pattern {
    AllUrls,
    Scheme {
        scheme: SchemePattern,
        host: HostPattern,
        port: Port,
        path: String,
    },
}

/// A parsed match pattern. Keeps the source text for display and storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchPattern {
    source: String,
    pattern: Pattern,
}

const ALL_URLS: &str = "<all_urls>";

impl MatchPattern {
    pub fn parse(source: &str) -> Result<Self, ManifestError> {
        let invalid = |reason| ManifestError::InvalidMatchPattern {
            pattern: source.to_owned(),
            reason,
        };

        if source == ALL_URLS {
            return Ok(Self {
                source: source.to_owned(),
                pattern: Pattern::AllUrls,
            });
        }

        let (scheme_text, rest) = source
            .split_once("://")
            .ok_or_else(|| invalid("no scheme"))?;
        let scheme = match scheme_text {
            "*" => SchemePattern::WebSchemes,
            other => SchemePattern::Exact(
                Scheme::parse(other).ok_or_else(|| invalid("unsupported scheme"))?,
            ),
        };

        let (authority, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => return Err(invalid("no path")),
        };
        if authority.contains('@') {
            return Err(invalid("credentials are not allowed"));
        }

        let (host_text, port) = split_port(authority).map_err(invalid)?;
        let is_file = matches!(scheme, SchemePattern::Exact(Scheme::File));
        let host = parse_host(host_text, is_file).map_err(invalid)?;
        if is_file && port != Port::Any {
            return Err(invalid("file patterns have no port"));
        }

        Ok(Self {
            source: source.to_owned(),
            pattern: Pattern::Scheme {
                scheme,
                host,
                port,
                path: path.to_owned(),
            },
        })
    }

    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Whether the pattern grants access to `url`. URLs with schemes a pattern cannot name never
    /// match, including `<all_urls>`.
    pub fn matches(&self, url: &Url) -> bool {
        let Some(url_scheme) = Scheme::of(url) else {
            return false;
        };
        let Pattern::Scheme {
            scheme,
            host,
            port,
            path,
        } = &self.pattern
        else {
            return true;
        };

        let scheme_matches = match scheme {
            SchemePattern::WebSchemes => matches!(url_scheme, Scheme::Http | Scheme::Https),
            SchemePattern::Exact(expected) => *expected == url_scheme,
        };
        scheme_matches
            && host_matches(host, url)
            && port_matches(port, url)
            && glob_matches(path, &path_and_query(url))
    }
}

impl fmt::Display for MatchPattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.source)
    }
}

fn split_port(authority: &str) -> Result<(&str, Port), &'static str> {
    // IPv6 literals are bracketed, so only a colon after the closing bracket starts a port.
    let colon = match authority.rfind(']') {
        Some(bracket) => authority[bracket..].find(':').map(|index| bracket + index),
        None => authority.rfind(':'),
    };
    let Some(colon) = colon else {
        return Ok((authority, Port::Any));
    };
    // A second colon outside an IPv6 literal is not a port separator.
    if !authority[..colon].contains(']') && authority[..colon].contains(':') {
        return Err("invalid host");
    }
    let port_text = &authority[colon + 1..];
    let port = if port_text == "*" {
        Port::Any
    } else {
        Port::Exact(port_text.parse().map_err(|_| "invalid port")?)
    };
    Ok((&authority[..colon], port))
}

fn parse_host(text: &str, is_file: bool) -> Result<HostPattern, &'static str> {
    if is_file {
        return if text.is_empty() {
            Ok(HostPattern::Any)
        } else {
            Err("file patterns have no host")
        };
    }
    if text.is_empty() {
        return Err("no host");
    }
    if text == "*" {
        return Ok(HostPattern::Any);
    }
    if let Some(domain) = text.strip_prefix("*.") {
        return Ok(HostPattern::Subdomains(normalise_host(domain)?));
    }
    if text.contains('*') {
        return Err("`*` is only allowed as the whole host or a leading `*.`");
    }
    Ok(HostPattern::Exact(normalise_host(text)?))
}

/// Lowercases and validates through the URL parser, so patterns and URLs spell hosts the same way.
fn normalise_host(text: &str) -> Result<String, &'static str> {
    if text.is_empty() {
        return Err("no host");
    }
    // The URL parser stops a host at these and ignores the rest, which would grant a different host
    // than the pattern reads as.
    if text.contains(|c: char| c.is_control() || c.is_whitespace() || "\\/?#@%".contains(c)) {
        return Err("invalid host");
    }
    let parsed = Url::parse(&format!("http://{text}/")).map_err(|_| "invalid host")?;
    match parsed.host() {
        Some(Host::Domain(domain)) => Ok(domain.to_owned()),
        Some(host @ (Host::Ipv4(_) | Host::Ipv6(_))) => Ok(host.to_string()),
        None => Err("invalid host"),
    }
}

fn host_matches(pattern: &HostPattern, url: &Url) -> bool {
    match pattern {
        HostPattern::Any => true,
        HostPattern::Exact(expected) => url_host(url).is_some_and(|host| host == *expected),
        HostPattern::Subdomains(domain) => url_host(url).is_some_and(|host| {
            host == *domain
                || host
                    .strip_suffix(domain.as_str())
                    .is_some_and(|prefix| prefix.ends_with('.'))
        }),
    }
}

fn url_host(url: &Url) -> Option<String> {
    match url.host()? {
        Host::Domain(domain) => Some(domain.to_owned()),
        host => Some(host.to_string()),
    }
}

fn port_matches(pattern: &Port, url: &Url) -> bool {
    match pattern {
        Port::Any => true,
        Port::Exact(expected) => url.port_or_known_default() == Some(*expected),
    }
}

fn path_and_query(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

/// Matches `text` against `pattern`, where `*` stands for any run of characters.
fn glob_matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut remainder) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return remainder.is_empty();
    };
    for part in parts {
        match remainder.find(part) {
            Some(index) => remainder = &remainder[index + part.len()..],
            None => return false,
        }
    }
    remainder.ends_with(last)
}

/// A set of patterns; it matches when any of them does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchPatternSet(Vec<MatchPattern>);

impl MatchPatternSet {
    pub fn parse<I, S>(sources: I) -> Result<Self, ManifestError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        sources
            .into_iter()
            .map(|source| MatchPattern::parse(source.as_ref()))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    pub fn matches(&self, url: &Url) -> bool {
        self.0.iter().any(|pattern| pattern.matches(url))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &MatchPattern> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str) -> MatchPattern {
        MatchPattern::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn hosts_the_url_parser_would_cut_short_are_refused() {
        for text in [
            "https://a.test?x.evil/*",
            "https://a.test#x/*",
            "https://a.test\\b.com/*",
            "https://a.test:443:444/*",
            "https://a.test%2eevil/*",
            "https://a.test b/*",
        ] {
            assert!(MatchPattern::parse(text).is_err(), "{text} was accepted");
        }
        assert!(MatchPattern::parse("https://[::1]:8080/*").is_ok());
    }

    #[test]
    fn exact_hosts_match_only_themselves() {
        let pattern = pattern("https://example.com/*");
        assert!(pattern.matches(&url("https://example.com/")));
        assert!(pattern.matches(&url("https://example.com/a/b?c=d")));
        assert!(!pattern.matches(&url("https://www.example.com/")));
        assert!(!pattern.matches(&url("https://example.com.evil.test/")));
        assert!(!pattern.matches(&url("https://evilexample.com/")));
        assert!(!pattern.matches(&url("http://example.com/")));
    }

    #[test]
    fn wildcard_subdomains_include_the_domain_but_not_lookalikes() {
        let pattern = pattern("*://*.example.com/*");
        assert!(pattern.matches(&url("https://example.com/")));
        assert!(pattern.matches(&url("http://a.b.example.com/x")));
        assert!(!pattern.matches(&url("https://notexample.com/")));
        assert!(!pattern.matches(&url("https://example.com.evil.test/")));
        assert!(!pattern.matches(&url("ftp://example.com/")));
    }

    #[test]
    fn star_scheme_is_http_or_https_only() {
        let pattern = pattern("*://*/*");
        assert!(pattern.matches(&url("http://a.test/")));
        assert!(pattern.matches(&url("https://a.test/")));
        assert!(!pattern.matches(&url("file:///etc/passwd")));
        assert!(!pattern.matches(&url("about:blank")));
        assert!(!pattern.matches(&url("data:text/html,hi")));
    }

    #[test]
    fn all_urls_never_reaches_unnameable_schemes() {
        let pattern = pattern("<all_urls>");
        assert!(pattern.matches(&url("https://a.test/")));
        assert!(pattern.matches(&url("file:///tmp/a.html")));
        assert!(!pattern.matches(&url("about:blank")));
        assert!(!pattern.matches(&url("chrome-extension://abc/page.html")));
        assert!(!pattern.matches(&url("javascript:alert(1)")));
        assert!(!pattern.matches(&url("blob:https://a.test/uuid")));
    }

    #[test]
    fn ports_are_exact_when_given_and_free_otherwise() {
        let with_port = pattern("http://127.0.0.1:8080/*");
        assert!(with_port.matches(&url("http://127.0.0.1:8080/x")));
        assert!(!with_port.matches(&url("http://127.0.0.1:9090/x")));
        assert!(!with_port.matches(&url("http://127.0.0.1/x")));

        let without_port = pattern("http://127.0.0.1/*");
        assert!(without_port.matches(&url("http://127.0.0.1:9090/x")));
        assert!(pattern("https://a.test:443/*").matches(&url("https://a.test/")));
        assert!(pattern("https://a.test:*/*").matches(&url("https://a.test:4000/")));
    }

    #[test]
    fn paths_are_globs_that_cover_the_query() {
        assert!(pattern("https://a.test/admin/*").matches(&url("https://a.test/admin/x")));
        assert!(!pattern("https://a.test/admin/*").matches(&url("https://a.test/administrator")));
        assert!(pattern("https://a.test/a*c").matches(&url("https://a.test/abbbc")));
        assert!(!pattern("https://a.test/a*c").matches(&url("https://a.test/abbbd")));
        assert!(pattern("https://a.test/*?q=1").matches(&url("https://a.test/p?q=1")));
        assert!(!pattern("https://a.test/exact").matches(&url("https://a.test/exact/more")));
    }

    #[test]
    fn hosts_compare_after_normalisation() {
        assert!(pattern("https://EXAMPLE.com/*").matches(&url("https://example.com/")));
        assert!(pattern("http://[::1]/*").matches(&url("http://[::1]:3000/")));
    }

    #[test]
    fn file_patterns_have_no_host_and_match_paths() {
        let pattern = pattern("file:///tmp/site/*");
        assert!(pattern.matches(&url("file:///tmp/site/a.html")));
        assert!(!pattern.matches(&url("file:///tmp/other/a.html")));
        assert!(!pattern.matches(&url("https://a.test/tmp/site/a")));
    }

    #[test]
    fn malformed_patterns_are_refused() {
        for text in [
            "",
            "example.com",
            "https://example.com",
            "https:///path",
            "ftp://example.com/*",
            "javascript:*",
            "https://exa*mple.com/*",
            "https://*example.com/*",
            "https://user@example.com/*",
            "https://a.test:99999/*",
            "file://host/*",
            "file://:80/*",
            "https://a b.test/*",
            "<all_urls>/",
            "chrome://settings/*",
        ] {
            assert!(
                MatchPattern::parse(text).is_err(),
                "{text:?} should be refused"
            );
        }
    }

    #[test]
    fn sets_match_when_any_member_does() {
        let set = MatchPatternSet::parse(["https://a.test/*", "https://b.test/*"]).unwrap();
        assert!(set.matches(&url("https://b.test/")));
        assert!(!set.matches(&url("https://c.test/")));
        assert!(!MatchPatternSet::default().matches(&url("https://a.test/")));
        assert!(MatchPatternSet::parse(["bad"]).is_err());
    }
}
