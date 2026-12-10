// SPDX-License-Identifier: GPL-3.0-only

//! The per-session host that `web_accessible_resources[].use_dynamic_url` gives a resource.
//!
//! A website that learns `chrome-extension://<id>/file` can tell which extension is installed, and can keep using
//! the URL for ever. A dynamic URL replaces the ID with a random host that stands for the extension only while it
//! is enabled, so neither is true of it. Chromium 159 shows the shape: a UUID, used by web pages and by
//! `runtime.getURL`, while the extension's own pages keep the permanent ID as their origin.
//!
//! The host is never an identity. Grants, storage, the origin of a document and every lookup that decides what an
//! extension may do use the permanent ID; the host is resolved to it first, here, and then forgotten. It is minted
//! again whenever the extension's generation changes (enable, disable, reload, a withdrawn grant) and at every start
//! of the browser, because nothing about it is stored.

/// A fresh host: a random version 4 UUID in lowercase, the form Chromium uses.
pub(crate) fn mint() -> String {
    let mut bytes = [0u8; 16];
    // The operating system's generator failing is not something a browser can carry on through: a predictable host
    // would be worse than none.
    getrandom::fill(&mut bytes).expect("the operating system has no source of randomness");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Whether `host` has the shape of a minted host. A shape check only; whether it is current is the registry's to say.
pub(crate) fn is_well_formed(host: &str) -> bool {
    let bytes = host.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minted_hosts_are_well_formed_version_4_and_distinct() {
        let hosts: Vec<String> = (0..64).map(|_| mint()).collect();
        for host in &hosts {
            assert!(is_well_formed(host), "{host}");
            assert_eq!(&host[14..15], "4");
            assert!(matches!(&host[19..20], "8" | "9" | "a" | "b"));
        }
        let mut unique = hosts.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), hosts.len());
    }

    #[test]
    fn other_hosts_are_not_taken_for_dynamic_ones() {
        for host in [
            "",
            "abcdefghijklmnopabcdefghijklmnop",
            "C35F7D19-92F9-4513-A3FF-9220FF0E52E2",
            "c35f7d19-92f9-4513-a3ff-9220ff0e52e",
            "c35f7d19_92f9_4513_a3ff_9220ff0e52e2",
            "c35f7d19-92f9-4513-a3ff-9220ff0e52eg",
        ] {
            assert!(!is_well_formed(host), "{host:?}");
        }
        assert!(is_well_formed("c35f7d19-92f9-4513-a3ff-9220ff0e52e2"));
    }
}
