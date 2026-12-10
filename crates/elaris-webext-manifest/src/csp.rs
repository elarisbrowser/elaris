// SPDX-License-Identifier: GPL-3.0-only

//! The `extension_pages` Content Security Policy.
//!
//! Chrome's Manifest V3 lets an extension tighten the policy of its own pages and forbids loosening
//! the parts that stop remote code. Elaris applies the same floor: scripts, workers and plugins may
//! come only from the extension's own package. The check here refuses a manifest that asks for
//! more, and [`ContentSecurityPolicy::header_value`] always yields a policy that has the floor, so
//! the guarantee does not depend on the manifest having been checked.
//!
//! The policy is handed to the web engine as a response header and enforced by its own CSP
//! implementation; this module only decides which policy that is.

use crate::error::ManifestError;

/// The policy a page gets when the manifest says nothing.
pub const DEFAULT_EXTENSION_PAGES: &str = "script-src 'self'; object-src 'self'";

/// Directives whose sources are restricted to the extension's own files.
const CODE_DIRECTIVES: &[&str] = &["script-src", "script-src-elem", "worker-src", "object-src"];
/// Source expressions those directives may use. Remote hosts, `'unsafe-inline'`, `'unsafe-eval'`,
/// hashes and nonces are all refused: each would let something other than the package run.
const CODE_SOURCES: &[&str] = &["'self'", "'none'", "'wasm-unsafe-eval'"];
/// Inline event-handler attributes are governed by this directive, and the only safe value is none.
const ATTRIBUTE_DIRECTIVE: &str = "script-src-attr";

const MAX_LENGTH: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentSecurityPolicy(String);

impl Default for ContentSecurityPolicy {
    fn default() -> Self {
        Self(DEFAULT_EXTENSION_PAGES.to_owned())
    }
}

impl ContentSecurityPolicy {
    /// Parses and checks the manifest's `content_security_policy.extension_pages`.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let invalid = |reason: String| ManifestError::InvalidField {
            field: "content_security_policy.extension_pages",
            reason,
        };
        if text.len() > MAX_LENGTH {
            return Err(invalid(format!("longer than {MAX_LENGTH} bytes")));
        }
        // A comma starts a second policy in a header, and control characters have no place in one.
        if text.contains(',') || text.chars().any(|c| c.is_control() || !c.is_ascii()) {
            return Err(invalid(
                "one policy of printable ASCII, without commas".into(),
            ));
        }
        for (name, sources) in directives(text) {
            if CODE_DIRECTIVES.contains(&name.as_str()) {
                if let Some(source) = sources
                    .iter()
                    .find(|source| !CODE_SOURCES.contains(&source.to_ascii_lowercase().as_str()))
                {
                    return Err(invalid(format!(
                        "`{name}` may only use 'self', 'none' and 'wasm-unsafe-eval', not `{source}`"
                    )));
                }
            } else if name == ATTRIBUTE_DIRECTIVE
                && sources
                    .iter()
                    .any(|source| !source.eq_ignore_ascii_case("'none'"))
            {
                return Err(invalid(format!("`{name}` may only be 'none'")));
            }
        }
        Ok(Self(text.trim().to_owned()))
    }

    /// The policy as the author wrote it (or the default).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The policy to send with a page of the extension: the author's, with the floor added for any
    /// code directive the author left out, so a page never falls back to `default-src` for scripts.
    pub fn header_value(&self) -> String {
        let present: Vec<String> = directives(&self.0).map(|(name, _)| name).collect();
        let mut policy = self.0.trim().trim_end_matches(';').to_owned();
        for floor in ["script-src", "object-src"] {
            if !present.iter().any(|name| name == floor) {
                if !policy.is_empty() {
                    policy.push_str("; ");
                }
                policy.push_str(floor);
                policy.push_str(" 'self'");
            }
        }
        // Without this an inline `onclick` would be governed by whatever `default-src` allows.
        if !present.iter().any(|name| name == ATTRIBUTE_DIRECTIVE) {
            policy.push_str("; script-src-attr 'none'");
        }
        policy
    }
}

/// `(lowercase name, sources)` of each directive. A directive repeated later in the policy is
/// ignored, as CSP specifies, so it cannot be used to slip a looser value past the first.
fn directives(policy: &str) -> impl Iterator<Item = (String, Vec<String>)> + '_ {
    let mut seen: Vec<String> = Vec::new();
    policy.split(';').filter_map(move |part| {
        let mut tokens = part.split_ascii_whitespace();
        let name = tokens.next()?.to_ascii_lowercase();
        if seen.contains(&name) {
            return None;
        }
        seen.push(name.clone());
        Some((name, tokens.map(str::to_owned).collect()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_and_chromes_usual_policies_pass() {
        assert!(ContentSecurityPolicy::parse(DEFAULT_EXTENSION_PAGES).is_ok());
        // Bitwarden's, for example.
        assert!(
            ContentSecurityPolicy::parse(
                "script-src 'self' 'wasm-unsafe-eval'; object-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:"
            )
            .is_ok()
        );
        assert!(ContentSecurityPolicy::parse("script-src 'none'").is_ok());
    }

    #[test]
    fn anything_that_lets_remote_or_inline_code_in_is_refused() {
        for bad in [
            "script-src 'self' 'unsafe-eval'",
            "script-src 'self' 'unsafe-inline'",
            "script-src 'self' https://cdn.example.com",
            "script-src *",
            "script-src 'self' 'sha256-abc='",
            "script-src 'self' 'nonce-abc'",
            "script-src-elem 'self' https:",
            "worker-src blob:",
            "object-src data:",
            "script-src 'self'; script-src-attr 'unsafe-inline'",
            "script-src 'SELF' 'UNSAFE-EVAL'",
            "script-src 'self', script-src *",
            "script-src 'self'\n; object-src *",
        ] {
            assert!(
                ContentSecurityPolicy::parse(bad).is_err(),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn a_looser_repeat_cannot_hide_behind_a_stricter_first() {
        // CSP ignores the second `script-src`, so this is as strict as the first; either reading is safe.
        assert!(ContentSecurityPolicy::parse("script-src 'self'; script-src *").is_ok());
        let policy = ContentSecurityPolicy::parse("script-src 'self'; script-src *").unwrap();
        assert!(
            policy
                .header_value()
                .starts_with("script-src 'self'; script-src *")
        );
    }

    #[test]
    fn the_header_always_has_the_floor() {
        let absent = ContentSecurityPolicy::parse("img-src 'self'").unwrap();
        assert_eq!(
            absent.header_value(),
            "img-src 'self'; script-src 'self'; object-src 'self'; script-src-attr 'none'"
        );
        // A fallback to `default-src *` would otherwise run remote scripts.
        let defaulted = ContentSecurityPolicy::parse("default-src *").unwrap();
        assert!(defaulted.header_value().contains("script-src 'self'"));
        assert_eq!(
            ContentSecurityPolicy::default().header_value(),
            "script-src 'self'; object-src 'self'; script-src-attr 'none'"
        );
    }
}
