// SPDX-License-Identifier: GPL-3.0-only

//! The vault file envelope: `ELPW`, a version byte, the vault's random 16-byte id, a random
//! 24-byte nonce, then the XChaCha20-Poly1305 ciphertext and tag. The 21-byte header is the
//! associated data, so changing it fails decryption like any other changed byte.
//!
//! The id names the vault's key in the credential store. A new vault gets a new id and key, so
//! two data directories or two copies of a profile never share or overwrite each other's key,
//! and clearing a vault can delete its key without decrypting it.

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, OsRng, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use super::VaultError;

const MAGIC: &[u8; 4] = b"ELPW";
const VERSION: u8 = 1;
pub const VAULT_ID_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + 1 + VAULT_ID_LEN;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// The random id that names a vault's key.
pub type VaultId = [u8; VAULT_ID_LEN];

/// A fresh random key for a new vault.
pub fn generate_key() -> Zeroizing<[u8; 32]> {
    Zeroizing::new(XChaCha20Poly1305::generate_key(&mut OsRng).into())
}

/// A fresh random id for a new vault.
pub fn generate_vault_id() -> VaultId {
    let mut id = [0; VAULT_ID_LEN];
    OsRng.fill_bytes(&mut id);
    id
}

/// Encrypts `plaintext` under `key` with a fresh random nonce, for the vault `id`.
pub fn seal(key: &[u8; 32], id: &VaultId, plaintext: &[u8]) -> Vec<u8> {
    let header = header(VERSION, id);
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

/// The id of the vault a file [`seal`] wrote, which names its key. Reads the header only, so it
/// needs no key.
pub fn vault_id(file: &[u8]) -> Result<VaultId, VaultError> {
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
    let start = MAGIC.len() + 1;
    Ok(file[start..HEADER_LEN]
        .try_into()
        .expect("the header holds a whole id"))
}

/// Decrypts a file [`seal`] wrote. A wrong key and a changed byte both fail authentication and
/// can't be told apart.
pub fn open(key: &[u8; 32], file: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    vault_id(file)?;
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

fn header(version: u8, id: &VaultId) -> [u8; HEADER_LEN] {
    let mut header = [0; HEADER_LEN];
    header[..MAGIC.len()].copy_from_slice(MAGIC);
    header[MAGIC.len()] = version;
    header[MAGIC.len() + 1..].copy_from_slice(id);
    header
}
