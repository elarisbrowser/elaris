// SPDX-License-Identifier: GPL-3.0-only

//! The vault file envelope: `ELPW`, a version byte, a random 24-byte nonce, then the
//! XChaCha20-Poly1305 ciphertext and tag. The 5-byte header is the associated data, so changing
//! it fails decryption like any other changed byte.

use chacha20poly1305::aead::{Aead, AeadCore, OsRng, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use super::VaultError;

const MAGIC: &[u8; 4] = b"ELPW";
const VERSION: u8 = 1;
const HEADER_LEN: usize = MAGIC.len() + 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// A fresh random key for a new vault.
pub fn generate_key() -> Zeroizing<[u8; 32]> {
    Zeroizing::new(XChaCha20Poly1305::generate_key(&mut OsRng).into())
}

/// Encrypts `plaintext` under `key` with a fresh random nonce.
pub fn seal(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let header = header(VERSION);
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .expect("XChaCha20-Poly1305 encrypts any vault-sized message");
    let mut file = Vec::with_capacity(HEADER_LEN + NONCE_LEN + ciphertext.len());
    file.extend_from_slice(&header);
    file.extend_from_slice(&nonce);
    file.extend_from_slice(&ciphertext);
    file
}

/// Decrypts a file [`seal`] wrote. A wrong key and a changed byte both fail authentication and
/// can't be told apart.
pub fn open(key: &[u8; 32], file: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if file.len() < HEADER_LEN + NONCE_LEN + TAG_LEN || !file.starts_with(MAGIC) {
        return Err(VaultError::Corrupt);
    }
    let version = file[MAGIC.len()];
    if version > VERSION {
        return Err(VaultError::NewerVersion(version.into()));
    }
    if version != VERSION {
        return Err(VaultError::Corrupt);
    }
    let (header, rest) = file.split_at(HEADER_LEN);
    let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| {
            VaultError::Locked(
                "the saved passwords can't be decrypted with the key in the credential store"
                    .to_owned(),
            )
        })
}

fn header(version: u8) -> [u8; HEADER_LEN] {
    let mut header = [0; HEADER_LEN];
    header[..MAGIC.len()].copy_from_slice(MAGIC);
    header[MAGIC.len()] = version;
    header
}
