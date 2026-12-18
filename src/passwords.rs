// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins: the in-memory vault model and save decisions.

#![expect(
    dead_code,
    reason = "The password service and UI that use the vault land in later changes"
)]

mod secret;
mod vault;

#[cfg(test)]
mod tests;

pub use secret::Secret;
