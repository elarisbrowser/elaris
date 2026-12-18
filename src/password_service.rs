// SPDX-License-Identifier: GPL-3.0-only

//! A profile's saved logins: the decrypted vault in memory, and its encrypted file on disk.
//!
//! The vault opens only when [`PasswordService::open`] is called, never at startup. Everything
//! that touches the credential store or the file runs on the service's own thread, since the store
//! can block on a system prompt. The key is 32 random bytes kept in the system credential store;
//! it is created on the first write, then the file.
//!
//! A file that can't be decrypted or decoded (missing or wrong key, damage, a newer format) leaves
//! the service [`PasswordStatus::Unavailable`]: changes are dropped and the file is never
//! overwritten.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use elaris::passwords::{Vault, crypto};
use elaris_core::context::ProfileId;
use elaris_ui::credentials::Credentials;
use zeroize::Zeroizing;

use crate::storage::{STORAGE_FLUSH_TIMEOUT, write_private_atomic};

#[cfg(test)]
mod tests;

const KEY_ACCOUNT: &str = "vault-key";

/// The credential store service that holds `profile`'s vault key.
pub(crate) fn key_service(profile: ProfileId) -> String {
    format!("org.elarisbrowser.Elaris.passwords.{}", profile.raw())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PasswordStatus {
    /// Not opened yet.
    Closed,
    /// The service thread is reading the key and the file.
    Opening,
    /// The vault is in memory and changes are saved.
    Ready,
    /// Saving is off; the reason is for Settings.
    Unavailable(String),
}

type Change = Box<dyn FnOnce(&mut Vault) + Send>;
type Key = Zeroizing<[u8; 32]>;

enum Command {
    Open,
    Change(Change),
    Flush(Sender<()>),
}

struct State {
    status: PasswordStatus,
    vault: Vault,
    revision: u64,
}

pub(crate) struct PasswordService {
    state: Arc<Mutex<State>>,
    commands: Mutex<Option<Sender<Command>>>,
    file: PathBuf,
    key_service: String,
    credentials: Credentials,
    /// Refuses a store that doesn't outlive the process; only tests turn this off.
    persistent_only: bool,
}

impl PasswordService {
    /// A service whose vault opens only over a store that keeps the key between launches:
    /// [`Credentials::system`] hands headless runs an in-memory store, and a file sealed with a
    /// key that is gone at exit could never be opened again.
    pub(crate) fn new(file: PathBuf, profile: ProfileId, credentials: Credentials) -> Arc<Self> {
        Self::with_key_service(file, key_service(profile), credentials, true)
    }

    /// A service over a test's in-memory store.
    #[cfg(test)]
    pub(crate) fn with_memory_store(
        file: PathBuf,
        profile: ProfileId,
        credentials: Credentials,
    ) -> Arc<Self> {
        Self::with_key_service(file, key_service(profile), credentials, false)
    }

    fn with_key_service(
        file: PathBuf,
        key_service: String,
        credentials: Credentials,
        persistent_only: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new(State {
                status: PasswordStatus::Closed,
                vault: Vault::default(),
                revision: 0,
            })),
            commands: Mutex::new(None),
            file,
            key_service,
            credentials,
            persistent_only,
        })
    }

    /// Starts loading the vault on the service thread. Calling it again does nothing.
    pub(crate) fn open(&self) {
        {
            let mut state = lock(&self.state);
            if state.status != PasswordStatus::Closed {
                return;
            }
            state.status = PasswordStatus::Opening;
            state.revision += 1;
        }
        self.send(Command::Open);
    }

    pub(crate) fn status(&self) -> PasswordStatus {
        lock(&self.state).status.clone()
    }

    /// Counts changes to the status and the vault, so windows know when to redraw.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the settings page redraws on it in a later task")
    )]
    pub(crate) fn revision(&self) -> u64 {
        lock(&self.state).revision
    }

    /// Reads the vault; `None` unless it is [`PasswordStatus::Ready`].
    pub(crate) fn read<R>(&self, f: impl FnOnce(&Vault) -> R) -> Option<R> {
        let state = lock(&self.state);
        (state.status == PasswordStatus::Ready).then(|| f(&state.vault))
    }

    /// Opens the vault if needed, then on the service thread applies `f`, wakes every window and
    /// writes the encrypted file. Dropped unless the vault opens [`PasswordStatus::Ready`].
    pub(crate) fn change(&self, f: impl FnOnce(&mut Vault) + Send + 'static) {
        self.open();
        self.send(Command::Change(Box::new(f)));
    }

    /// Blocks until the commands queued so far are done.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "quitting uses the bounded flush")
    )]
    pub(crate) fn flush(&self) {
        let Some(commands) = lock(&self.commands).clone() else {
            return;
        };
        let (done, wait) = mpsc::channel();
        if commands.send(Command::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// Waits for the commands queued so far, as closing storage does: no longer than its
    /// timeout, since the service thread can be stuck behind a keyring prompt.
    pub(crate) fn flush_on_close(&self) -> Result<(), String> {
        self.flush_within(STORAGE_FLUSH_TIMEOUT)
    }

    /// [`PasswordService::flush`] that gives up after `timeout`.
    fn flush_within(&self, timeout: Duration) -> Result<(), String> {
        let Some(commands) = lock(&self.commands).clone() else {
            return Ok(());
        };
        let (done, wait) = mpsc::channel();
        if commands.send(Command::Flush(done)).is_err() {
            return Err("the password service stopped".to_owned());
        }
        wait.recv_timeout(timeout)
            .map_err(|error| format!("waiting for pending password writes: {error}"))
    }

    fn send(&self, command: Command) {
        let mut commands = lock(&self.commands);
        if commands.is_none() {
            match self.spawn() {
                Ok(sender) => *commands = Some(sender),
                Err(error) => {
                    drop(commands);
                    elaris_core::log::error!(
                        "storage",
                        "cannot start the password service: {error}"
                    );
                    set_status(
                        &self.state,
                        PasswordStatus::Unavailable(format!(
                            "the password service can't start: {error}"
                        )),
                    );
                    return;
                }
            }
        }
        let sent = commands
            .as_ref()
            .is_some_and(|sender| sender.send(command).is_ok());
        drop(commands);
        if !sent {
            set_status(
                &self.state,
                PasswordStatus::Unavailable("the password service stopped".to_owned()),
            );
        }
    }

    fn spawn(&self) -> io::Result<Sender<Command>> {
        let (sender, receiver) = mpsc::channel();
        let worker = Worker {
            state: Arc::clone(&self.state),
            file: self.file.clone(),
            key_service: self.key_service.clone(),
            credentials: self.credentials.clone(),
            persistent_only: self.persistent_only,
            key: None,
        };
        std::thread::Builder::new()
            .name("elaris-passwords".to_owned())
            .spawn(move || worker.run(receiver))?;
        Ok(sender)
    }
}

/// The service thread's side: the only place the key, the credential store and the file are used.
struct Worker {
    state: Arc<Mutex<State>>,
    file: PathBuf,
    key_service: String,
    credentials: Credentials,
    persistent_only: bool,
    key: Option<Key>,
}

impl Worker {
    fn run(mut self, commands: Receiver<Command>) {
        for command in commands {
            match command {
                Command::Open => self.open(),
                Command::Change(change) => self.change(change),
                Command::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    }

    fn open(&mut self) {
        match self.load() {
            Ok((vault, key)) => {
                self.key = key;
                let mut state = lock(&self.state);
                state.vault = vault;
                state.status = PasswordStatus::Ready;
                state.revision += 1;
                drop(state);
                crate::engine::wake_all_windows();
            }
            Err(reason) => {
                elaris_core::log::warn!("storage", "saved passwords are unavailable: {reason}");
                set_status(&self.state, PasswordStatus::Unavailable(reason));
            }
        }
    }

    fn load(&self) -> Result<(Vault, Option<Key>), String> {
        if self.persistent_only && !self.credentials.is_persistent() {
            return Err("the system keyring is not available in this session".to_owned());
        }
        let stored = self
            .credentials
            .read(&self.key_service)
            .map_err(|error| error.to_string())?;
        let bytes = match std::fs::read(&self.file) {
            Ok(bytes) => bytes,
            // Nothing saved yet. A key left without a file is reused by the first write.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = stored.and_then(|credential| key_from(credential.secret()));
                return Ok((Vault::default(), key));
            }
            Err(error) => return Err(format!("the saved passwords file can't be read: {error}")),
        };
        let stored = stored.ok_or_else(|| {
            "the key for the saved passwords is missing from the credential store".to_owned()
        })?;
        let key = key_from(stored.secret()).ok_or_else(|| {
            "the key for the saved passwords in the credential store is damaged".to_owned()
        })?;
        let plaintext = crypto::open(&key, &bytes).map_err(|error| error.to_string())?;
        let vault = Vault::decode(&plaintext).map_err(|error| error.to_string())?;
        Ok((vault, Some(key)))
    }

    fn change(&mut self, change: Change) {
        if lock(&self.state).status != PasswordStatus::Ready {
            return;
        }
        if self.key.is_none() {
            let key = crypto::generate_key();
            if let Err(error) = self
                .credentials
                .write(&self.key_service, KEY_ACCOUNT, &key[..])
            {
                elaris_core::log::warn!("storage", "cannot store the password key: {error}");
                set_status(&self.state, PasswordStatus::Unavailable(error.to_string()));
                return;
            }
            self.key = Some(key);
        }
        let plaintext = {
            let mut state = lock(&self.state);
            change(&mut state.vault);
            state.revision += 1;
            state.vault.encode()
        };
        crate::engine::wake_all_windows();
        let key = self.key.as_ref().expect("key stored above");
        let sealed = crypto::seal(key, &plaintext);
        drop(plaintext);
        if let Err(error) = write_private_atomic(&self.file, &sealed, "passwords") {
            elaris_core::log::error!("storage", "cannot save passwords: {error}");
        }
    }
}

fn key_from(secret: &[u8]) -> Option<Key> {
    <[u8; 32]>::try_from(secret).ok().map(Zeroizing::new)
}

fn set_status(state: &Mutex<State>, status: PasswordStatus) {
    let mut state = lock(state);
    if state.status != status {
        state.status = status;
        state.revision += 1;
        drop(state);
        crate::engine::wake_all_windows();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
