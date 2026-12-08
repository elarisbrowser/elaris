// SPDX-License-Identifier: GPL-3.0-only

//! Paths inside an extension package, as manifests spell them.
//!
//! This is the syntactic half of resource safety: a path is relative, uses `/`, and never names the
//! parent directory. Whether the file really lies inside the extension once symlinks are followed is
//! decided where the filesystem is touched.

use std::fmt;

use crate::error::ManifestError;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourcePath(String);

impl ResourcePath {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let invalid = |reason: &str| ManifestError::InvalidField {
            field: "resource path",
            reason: format!("{text:?}: {reason}"),
        };

        // A leading slash is how Chrome packages spell a path from the extension root, so it is
        // accepted and dropped; everything else about the path must already be clean.
        let relative = text.strip_prefix('/').unwrap_or(text);
        if relative.is_empty() {
            return Err(invalid("empty"));
        }
        if relative.contains(['\\', '\0', '?', '#', '%']) {
            return Err(invalid("contains a character that is not allowed"));
        }
        if relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(invalid("empty, `.` and `..` segments are not allowed"));
        }
        // A drive letter would make this absolute on Windows.
        if relative
            .split('/')
            .next()
            .is_some_and(|first| first.contains(':'))
        {
            return Err(invalid("looks like a drive or scheme"));
        }
        Ok(Self(relative.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Display for ResourcePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_relative_paths_pass_and_a_leading_slash_is_dropped() {
        assert_eq!(ResourcePath::parse("a.js").unwrap().as_str(), "a.js");
        assert_eq!(ResourcePath::parse("/js/a.js").unwrap().as_str(), "js/a.js");
        assert_eq!(
            ResourcePath::parse("js/a.js")
                .unwrap()
                .segments()
                .collect::<Vec<_>>(),
            ["js", "a.js"]
        );
    }

    #[test]
    fn traversal_and_odd_spellings_are_refused() {
        for text in [
            "",
            "/",
            "..",
            "../a.js",
            "a/../b.js",
            "a/./b.js",
            "a//b.js",
            "a/",
            "a\\b.js",
            "..\\a.js",
            "%2e%2e/a.js",
            "a%2fb.js",
            "a.js?x",
            "a.js#x",
            "C:/a.js",
            "file:///etc/passwd",
            "a\0.js",
            "//etc/passwd",
        ] {
            assert!(
                ResourcePath::parse(text).is_err(),
                "{text:?} should be refused"
            );
        }
    }
}
