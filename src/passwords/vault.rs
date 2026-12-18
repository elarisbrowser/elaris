// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::Secret;

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub id: u64,
    pub origin: String,
    pub username: String,
    pub password: Secret,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOffer {
    Nothing,
    Save,
    Update { id: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    Corrupt,
    NewerVersion(u32),
    Locked(String),
    Unavailable(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt => f.write_str("the saved passwords file is damaged"),
            Self::NewerVersion(version) => write!(
                f,
                "the saved passwords file was written by a newer Elaris (format {version})"
            ),
            Self::Locked(reason) | Self::Unavailable(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for VaultError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vault {
    version: u32,
    logins: Vec<Login>,
    never: BTreeSet<String>,
    next_id: u64,
}

impl Default for Vault {
    fn default() -> Self {
        Self {
            version: VERSION,
            logins: Vec::new(),
            never: BTreeSet::new(),
            next_id: 1,
        }
    }
}

impl Vault {
    pub fn logins_for<'a>(&'a self, origin: &str) -> impl Iterator<Item = &'a Login> {
        let mut matches: Vec<&Login> = self.logins.iter().filter(|l| l.origin == origin).collect();
        matches.sort_by(|a, b| a.username.cmp(&b.username).then(a.id.cmp(&b.id)));
        matches.into_iter()
    }

    pub fn decide(&self, origin: &str, username: &str, password: &Secret) -> SaveOffer {
        if password.is_empty() || self.is_never(origin) {
            return SaveOffer::Nothing;
        }
        match self
            .logins
            .iter()
            .find(|l| l.origin == origin && l.username == username)
        {
            None => SaveOffer::Save,
            Some(login) if login.password == *password => SaveOffer::Nothing,
            Some(login) => SaveOffer::Update { id: login.id },
        }
    }

    pub fn save(&mut self, origin: &str, username: &str, password: Secret, now_ms: i64) -> u64 {
        if let Some(login) = self
            .logins
            .iter_mut()
            .find(|l| l.origin == origin && l.username == username)
        {
            login.password = password;
            login.updated_ms = now_ms;
            return login.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.logins.push(Login {
            id,
            origin: origin.to_owned(),
            username: username.to_owned(),
            password,
            created_ms: now_ms,
            updated_ms: now_ms,
        });
        id
    }

    pub fn edit(&mut self, id: u64, username: &str, password: Secret, now_ms: i64) -> bool {
        let Some(login) = self.logins.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        login.username = username.to_owned();
        login.password = password;
        login.updated_ms = now_ms;
        true
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let before = self.logins.len();
        self.logins.retain(|l| l.id != id);
        self.logins.len() != before
    }

    /// Puts a deleted login back as it was, under a new id. Returns that id, or `None` when a
    /// login for its origin and username was saved since, which keeps its place.
    pub fn restore(&mut self, login: Login) -> Option<u64> {
        if self
            .logins
            .iter()
            .any(|l| l.origin == login.origin && l.username == login.username)
        {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.logins.push(Login { id, ..login });
        Some(id)
    }

    pub fn never(&mut self, origin: &str) {
        self.never.insert(origin.to_owned());
    }

    pub fn forget_never(&mut self, origin: &str) -> bool {
        self.never.remove(origin)
    }

    pub fn is_never(&self, origin: &str) -> bool {
        self.never.contains(origin)
    }

    pub fn logins(&self) -> &[Login] {
        &self.logins
    }

    pub fn never_list(&self) -> impl Iterator<Item = &str> {
        self.never.iter().map(String::as_str)
    }

    /// Drops every login and the never list; ids are still never reused.
    pub fn clear(&mut self) {
        self.logins.clear();
        self.never.clear();
    }

    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(serde_json::to_vec(self).expect("vault serialises to JSON"))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, VaultError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        let header: Header = serde_json::from_slice(bytes).map_err(|_| VaultError::Corrupt)?;
        if header.version > VERSION {
            return Err(VaultError::NewerVersion(header.version));
        }
        let vault: Self = serde_json::from_slice(bytes).map_err(|_| VaultError::Corrupt)?;
        if vault.version != VERSION {
            return Err(VaultError::Corrupt);
        }
        Ok(vault)
    }
}
