// SPDX-License-Identifier: GPL-3.0-only

//! Stable extension identities.
//!
//! The scheme is the one Chromium uses, so a packed or unpacked extension that carries a `key` keeps
//! the ID it has in Chrome: the first 16 bytes of the SHA-256 of the DER public key, each hex digit
//! written as a letter from `a` to `p`. An unpacked extension without a key is identified by its
//! absolute path, which is stable for as long as the directory stays where it is.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::error::ManifestError;

const ID_LENGTH: usize = 32;
const DIGEST_BYTES: usize = ID_LENGTH / 2;

/// A 32-letter extension ID in the alphabet `a`–`p`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtensionId(String);

impl ExtensionId {
    /// Parses an ID that was stored or received, rejecting anything outside the alphabet.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let valid =
            text.len() == ID_LENGTH && text.bytes().all(|byte| (b'a'..=b'p').contains(&byte));
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(ManifestError::InvalidId(text.to_owned()))
        }
    }

    /// The ID of an extension with a DER-encoded public key.
    pub fn from_public_key(der: &[u8]) -> Self {
        Self::from_digest_of(der)
    }

    /// The ID of an extension whose manifest `key` is the base64 text Chrome uses.
    pub fn from_manifest_key(key: &str) -> Result<Self, ManifestError> {
        let compact: String = key.split_whitespace().collect();
        let der = STANDARD
            .decode(compact)
            .map_err(|_| ManifestError::InvalidKey)?;
        if der.is_empty() {
            return Err(ManifestError::InvalidKey);
        }
        Ok(Self::from_public_key(&der))
    }

    /// The ID of an unpacked extension without a key, from the bytes of its canonical path.
    pub fn from_unpacked_path(path: &[u8]) -> Self {
        Self::from_digest_of(path)
    }

    fn from_digest_of(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut id = String::with_capacity(ID_LENGTH);
        for byte in &digest[..DIGEST_BYTES] {
            id.push(hex_digit_as_letter(byte >> 4));
            id.push(hex_digit_as_letter(byte & 0x0f));
        }
        Self(id)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hex_digit_as_letter(digit: u8) -> char {
    char::from(b'a' + digit)
}

impl fmt::Display for ExtensionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_map_to_the_letters_a_to_p() {
        assert_eq!(hex_digit_as_letter(0), 'a');
        assert_eq!(hex_digit_as_letter(15), 'p');
    }

    #[test]
    fn ids_have_the_chromium_shape() {
        let id = ExtensionId::from_unpacked_path(b"/tmp/example");
        assert_eq!(id.as_str().len(), 32);
        assert!(
            id.as_str()
                .bytes()
                .all(|byte| (b'a'..=b'p').contains(&byte))
        );
        assert_eq!(ExtensionId::parse(id.as_str()).unwrap(), id);
    }

    #[test]
    fn the_same_input_gives_the_same_id_and_different_inputs_differ() {
        let first = ExtensionId::from_unpacked_path(b"/a");
        assert_eq!(first, ExtensionId::from_unpacked_path(b"/a"));
        assert_ne!(first, ExtensionId::from_unpacked_path(b"/b"));
    }

    // SHA-256("") starts e3b0c442 98fc1c14 9afbf4c8 996fb924; each nibble becomes a letter.
    #[test]
    fn the_digest_prefix_is_mapped_nibble_by_nibble() {
        let id = ExtensionId::from_public_key(b"");
        assert_eq!(id.as_str(), "odlameecjipmbmbejkplpemijjgpljce");
    }

    // The `key` of the published icloud passwords extension and the ID the Chrome Web Store gives it.
    #[test]
    fn a_published_icloud_passwords_key_gives_its_store_id() {
        let key = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAk4xPYZla5XqlDN0PPiLCQAYRqdaR06jSl3sntEE5jHoe7XldFqhsdBSp4L8mozwjCwi6z5YtEpTV1L2k4WYmDuiwoH7YKGlQD/YbC8QMcPvGLWOr8WYfXWtECKv0Nx7Tahk8nCIDWgJVm8YmPIDhPv4o5VVrq6aUveCKvTOskHWFyRzSTC2VKpzIVX7F65UzqqOmqLfMpo6lfaLcKSC7G6oQLA/wS7hcGZEwZ11si6XWR4o/hDuUSt6zdacy/sc7H80eH3lMnEmvb6HoB7+KvxfGIU7dqRmhA/w/X0qkiIJYeoo4tZrNxBj7TTLz9hnHUbMRwJqsoIU+pkoprgFWDQIDAQAB";
        assert_eq!(
            ExtensionId::from_manifest_key(key).unwrap().as_str(),
            "pejdijmoenmkgeppbflobdenhhabjlaj"
        );
    }

    // The `key` of the published proton pass extension and the ID the Chrome Web Store gives it.
    #[test]
    fn a_published_proton_pass_key_gives_its_store_id() {
        let key = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAiZt8pKnvrDkvOuKzjfj1TtrPc0lwlUc/pvAOAoLmtQ9i5IdVisA7m4zqLKFONapyI3FWPsThpGRteYpLSgIf0LY8E2TGCHRDobYMLagS7OAbVySapvYCqj4LBQ7EOSYNVOEOUgyTAWqDB4udB6vgQXkRV6f2n2hAsAvrkutW1U4Unovg1zksp24bOTwyOxM5rJ6vbqGVzuhiblqaOpinmN+TQ53+8xCmVduWrQCMO3I+/hOPmw6S9nPMFj1Wsc+qIsNMCLT8kEGRGa51gw7ZK7TaYQ1MGB/O+lbUjcL5bjYYvcYXA7bL3Ol8vhSLN5yhhxox9w19O/+bwoyib4OAHQIDAQAB";
        assert_eq!(
            ExtensionId::from_manifest_key(key).unwrap().as_str(),
            "ghmbeldphafepmbegfdlkpapadhbakde"
        );
    }

    #[test]
    fn manifest_keys_ignore_line_breaks_and_reject_garbage() {
        let der = [1u8, 2, 3, 4];
        let encoded = STANDARD.encode(der);
        let wrapped = format!("{}\n{}", &encoded[..4], &encoded[4..]);
        assert_eq!(
            ExtensionId::from_manifest_key(&wrapped).unwrap(),
            ExtensionId::from_public_key(&der)
        );
        assert!(ExtensionId::from_manifest_key("not base64!").is_err());
        assert!(ExtensionId::from_manifest_key("").is_err());
    }

    #[test]
    fn parse_rejects_wrong_length_and_alphabet() {
        assert!(ExtensionId::parse("abc").is_err());
        assert!(ExtensionId::parse(&"q".repeat(32)).is_err());
        assert!(ExtensionId::parse(&"A".repeat(32)).is_err());
        assert!(ExtensionId::parse(&"a".repeat(32)).is_ok());
    }
}
