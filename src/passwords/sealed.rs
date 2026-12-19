// SPDX-License-Identifier: GPL-3.0-only

//! Secrets kept sealed in memory: encrypted under a random key made for this process, so a core
//! dump or a swapped-out page of the vault holds ciphertext only. A password is in the clear only
//! while it is compared, filled, shown, copied or written to the file.
//!
//! The process key should live where dumps and swap don't reach; the browser hands sealing such
//! memory with [`use_key_memory`] before it opens a vault. Without it, as in tests, the key lives
//! on the heap.

use std::fmt;
use std::sync::OnceLock;

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, OsRng};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, Zeroizing};

use super::Secret;

const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

static KEY: OnceLock<&'static [u8; 32]> = OnceLock::new();

/// Makes `memory` hold the process key: filled with random bytes and used from now on. Returns
/// whether it is used; once anything was sealed the key stays where it is.
pub fn use_key_memory(memory: &'static mut [u8; 32]) -> bool {
    let mut installed = false;
    KEY.get_or_init(|| {
        OsRng.fill_bytes(memory);
        installed = true;
        memory
    });
    installed
}

fn key() -> &'static [u8; 32] {
    KEY.get_or_init(|| {
        let key: &'static mut [u8; 32] = Box::leak(Box::new([0; 32]));
        OsRng.fill_bytes(key);
        key
    })
}

/// Bytes encrypted under the process key.
#[derive(Clone)]
pub struct Sealed {
    nonce: [u8; NONCE_LEN],
    ciphertext: Box<[u8]>,
}

impl Sealed {
    pub fn seal(plaintext: &[u8]) -> Self {
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let ciphertext = XChaCha20Poly1305::new(key().into())
            .encrypt(&nonce, plaintext)
            .expect("XChaCha20-Poly1305 encrypts any secret-sized message");
        Self {
            nonce: nonce.into(),
            ciphertext: ciphertext.into_boxed_slice(),
        }
    }

    pub fn unseal(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(
            XChaCha20Poly1305::new(key().into())
                .decrypt(XNonce::from_slice(&self.nonce), &*self.ciphertext)
                .expect("sealed in this process under its key"),
        )
    }

    /// The plaintext's length in bytes.
    fn len(&self) -> usize {
        self.ciphertext.len() - TAG_LEN
    }
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sealed([redacted])")
    }
}

/// A password kept sealed in memory. [`SealedSecret::unseal`] gives a [`Secret`] for the moment
/// it is used.
///
/// Serialisation writes the plain password as hex, so only write it inside the encrypted vault
/// envelope. Hex has no character JSON escapes, so reading borrows it from the decrypted buffer
/// rather than copying it to a scratch buffer that isn't wiped.
#[derive(Clone)]
pub struct SealedSecret(Sealed);

impl SealedSecret {
    pub fn new(secret: &Secret) -> Self {
        Self(Sealed::seal(secret.expose().as_bytes()))
    }

    pub fn unseal(&self) -> Secret {
        let mut bytes = self.0.unseal();
        let bytes = std::mem::take(&mut *bytes);
        Secret::new(String::from_utf8(bytes).expect("sealed from a string"))
    }

    pub fn is_empty(&self) -> bool {
        self.0.len() == 0
    }

    /// Whether this is `secret`.
    pub fn matches(&self, secret: &Secret) -> bool {
        self.0.len() == secret.expose().len() && self.unseal() == *secret
    }
}

impl PartialEq for SealedSecret {
    fn eq(&self, other: &Self) -> bool {
        self.matches(&other.unseal())
    }
}

impl Eq for SealedSecret {}

impl fmt::Debug for SealedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl Serialize for SealedSecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let plain = self.0.unseal();
        let mut hex = Zeroizing::new(String::with_capacity(plain.len() * 2));
        for byte in plain.iter() {
            hex.push(char::from(HEX[usize::from(byte >> 4)]));
            hex.push(char::from(HEX[usize::from(byte & 0xf)]));
        }
        serializer.serialize_str(&hex)
    }
}

impl<'de> Deserialize<'de> for SealedSecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = <&'de str>::deserialize(deserializer)?;
        let bytes = decode_hex(hex).ok_or_else(|| D::Error::custom("a password isn't hex"))?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(_) => return Err(D::Error::custom("a password isn't UTF-8")),
        };
        Ok(Self(Sealed::seal(text.as_bytes())))
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn decode_hex(hex: &str) -> Option<Zeroizing<Vec<u8>>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(pairs.len()));
    for &[high, low] in pairs {
        let (Some(high), Some(low)) = (digit(high), digit(low)) else {
            bytes.zeroize();
            return None;
        };
        bytes.push(high << 4 | low);
    }
    Some(bytes)
}

/// A buffer that grows without leaving copies behind: each time it outgrows its allocation it
/// moves to a larger one and wipes the old, and it wipes the last on drop.
#[derive(Default)]
pub(super) struct WipingBuffer(Zeroizing<Vec<u8>>);

impl WipingBuffer {
    pub(super) fn into_inner(self) -> Zeroizing<Vec<u8>> {
        self.0
    }
}

impl std::io::Write for WipingBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let needed = self.0.len() + bytes.len();
        if needed > self.0.capacity() {
            let mut grown = Zeroizing::new(Vec::with_capacity(needed.max(256).next_power_of_two()));
            grown.extend_from_slice(&self.0);
            // Dropping the old buffer wipes it, spare capacity included.
            self.0 = grown;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
