// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins: the in-memory vault model and save decisions.

pub mod crypto;
pub mod sealed;
mod secret;
mod vault;

#[cfg(test)]
mod tests;

pub use sealed::SealedSecret;
pub use secret::Secret;
pub use vault::{Login, SaveOffer, Vault, VaultError};
