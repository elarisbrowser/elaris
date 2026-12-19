// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::sealed::WipingBuffer;
use super::{SealedSecret, Secret};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub id: u64,
    pub origin: String,
    pub username: String,
    pub password: SealedSecret,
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
    /// Counts clears in this process, so an undo from before one puts nothing back.
    #[serde(skip)]
    generation: u64,
}

impl Default for Vault {
    fn default() -> Self {
        Self {
            version: VERSION,
            logins: Vec::new(),
            never: BTreeSet::new(),
            next_id: 1,
            generation: 0,
        }
    }
}

impl Vault {
    pub fn logins_for<'a>(&'a self, origin: &str) -> impl Iterator<Item = &'a Login> {
        let mut matches: Vec<&Login> = self.logins.iter().filter(|l| l.origin == origin).collect();
        matches.sort_by(|a, b| a.username.cmp(&b.username).then(a.id.cmp(&b.id)));
        matches.into_iter()
    }

    /// What to offer for a login a form submitted. `current` is the old password a
    /// change-password form also sent, if any, which finds the login to update when the form
    /// sent no username.
    pub fn decide(
        &self,
        origin: &str,
        username: &str,
        password: &Secret,
        current: Option<&Secret>,
    ) -> SaveOffer {
        if password.is_empty() || self.is_never(origin) {
            return SaveOffer::Nothing;
        }
        let mut site = self.logins.iter().filter(|l| l.origin == origin);
        if !username.is_empty() {
            return match site.find(|l| l.username == username) {
                None => SaveOffer::Save,
                Some(login) if login.password.matches(password) => SaveOffer::Nothing,
                Some(login) => SaveOffer::Update { id: login.id },
            };
        }
        // No username: a password-only login or a change-password form.
        let site: Vec<&Login> = site.collect();
        if site.iter().any(|l| l.password.matches(password)) {
            return SaveOffer::Nothing;
        }
        let found = current
            .filter(|current| !current.is_empty())
            .and_then(|current| site.iter().find(|l| l.password.matches(current)))
            .or_else(|| site.iter().find(|l| l.username.is_empty()))
            .or_else(|| match (current, site.as_slice()) {
                (Some(current), [only]) if !current.is_empty() => Some(only),
                _ => None,
            });
        match found {
            Some(login) => SaveOffer::Update { id: login.id },
            None => SaveOffer::Save,
        }
    }

    /// Does what [`Vault::decide`] offers: updates the matched login's password, keeping its
    /// username, or saves a new login. Returns the login's id, or `None` when there was nothing to
    /// do.
    pub fn accept(
        &mut self,
        origin: &str,
        username: &str,
        password: Secret,
        current: Option<&Secret>,
        now_ms: i64,
    ) -> Option<u64> {
        match self.decide(origin, username, &password, current) {
            SaveOffer::Nothing => None,
            SaveOffer::Save => Some(self.save(origin, username, password, now_ms)),
            SaveOffer::Update { id } => self.set_password(id, &password, now_ms).then_some(id),
        }
    }

    pub fn save(&mut self, origin: &str, username: &str, password: Secret, now_ms: i64) -> u64 {
        if let Some(login) = self
            .logins
            .iter_mut()
            .find(|l| l.origin == origin && l.username == username)
        {
            login.password = SealedSecret::new(&password);
            login.updated_ms = now_ms;
            return login.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.logins.push(Login {
            id,
            origin: origin.to_owned(),
            username: username.to_owned(),
            password: SealedSecret::new(&password),
            created_ms: now_ms,
            updated_ms: now_ms,
        });
        id
    }

    /// Changes the login's username, and its password unless `password` is `None`.
    pub fn edit(
        &mut self,
        id: u64,
        username: &str,
        password: Option<&Secret>,
        now_ms: i64,
    ) -> bool {
        let Some(login) = self.logins.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        login.username = username.to_owned();
        if let Some(password) = password {
            login.password = SealedSecret::new(password);
        }
        login.updated_ms = now_ms;
        true
    }

    pub fn set_password(&mut self, id: u64, password: &Secret, now_ms: i64) -> bool {
        let Some(login) = self.logins.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        login.password = SealedSecret::new(password);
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

    /// Drops every login and the never list; ids are still never reused, and an undo from before
    /// puts nothing back.
    pub fn clear(&mut self) {
        self.logins.clear();
        self.never.clear();
        self.generation += 1;
    }

    /// An empty vault that follows this one: ids are not reused and an undo from before puts
    /// nothing back.
    pub fn cleared(&self) -> Self {
        let mut vault = Self {
            next_id: self.next_id,
            generation: self.generation,
            ..Self::default()
        };
        vault.generation += 1;
        vault
    }

    /// This vault, read from the file, after `generation` clears in this process.
    pub fn following(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    /// Counts clears in this process. See [`Vault::clear`].
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The vault as JSON, passwords as hex. Grows without leaving partial copies in freed memory.
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut buffer = WipingBuffer::default();
        serde_json::to_writer(&mut buffer, self).expect("vault serialises to JSON");
        buffer.into_inner()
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
        let mut vault: Self = serde_json::from_slice(bytes).map_err(|_| VaultError::Corrupt)?;
        if vault.version != VERSION {
            return Err(VaultError::Corrupt);
        }
        // Never hand out an id a login has.
        let highest = vault.logins.iter().map(|l| l.id).max().unwrap_or(0);
        vault.next_id = vault.next_id.max(highest.saturating_add(1));
        Ok(vault)
    }
}
