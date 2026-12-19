// SPDX-License-Identifier: GPL-3.0-only

//! A profile's saved logins: the vault in memory, and its encrypted file on disk.
//!
//! The vault opens only when [`PasswordService::open`] is called, never at startup. Everything
//! that touches the credential store or the file runs on the service's own thread, since the store
//! can block on a system prompt. Each vault file names its key by a random id in its header; the
//! key is 32 random bytes kept in the system credential store under that id. Both are made on the
//! first write. In memory the passwords and the key stay sealed (see
//! [`elaris::passwords::sealed`]).
//!
//! The key's account in the store names the path of the vault file that made it. A copy of the
//! profile elsewhere opens with the same key, but leaves it alone when its passwords are cleared
//! or it is deleted, so the original keeps working.
//!
//! The service thread holds a lock beside the file, so a second Elaris over the same profile
//! reports [`PasswordStatus::InUse`] instead of overwriting the first's saves. A file that can't
//! be decrypted or decoded (missing or wrong key, damage, a newer format) leaves the service
//! [`PasswordStatus::Unreadable`]: changes are refused and the file is never overwritten, until
//! the person removes the saved passwords with [`PasswordService::clear`].

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use elaris::passwords::Vault;
use elaris::passwords::crypto::{self, VaultId};
use elaris::passwords::sealed::Sealed;
use elaris_ui::credentials::{CredentialError, Credentials};
use zeroize::Zeroizing;

use crate::storage::{STORAGE_FLUSH_TIMEOUT, write_private_atomic};

#[cfg(test)]
mod tests;

const KEY_ACCOUNT: &str = "vault-key";
/// The prefix of the vault file's temporary siblings, which an interrupted write can leave.
const TEMP_PREFIX: &str = "passwords";
/// How long opening waits for a closing service of the same profile to let go of the file.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The credential store service that holds the key of the vault `id`.
pub(crate) fn key_service(id: &VaultId) -> String {
    let mut name = String::from("org.elarisbrowser.Elaris.passwords.");
    for byte in id {
        name.push_str(&format!("{byte:02x}"));
    }
    name
}

/// The credential store account of the key a vault file at `file` makes: `vault-key` and a hash
/// of the file's absolute path. A copy of the profile at another path shares the key but not the
/// account, so it never deletes the key.
pub(crate) fn key_account(file: &Path) -> String {
    let path = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    let hash = blake3::hash(path.as_os_str().as_encoded_bytes()).to_hex();
    format!("{KEY_ACCOUNT} {}", &hash[..32])
}

/// The key of the vault file at `file`, as the credential store names it, read from the file's
/// header. `None` when there is no file or it isn't a vault.
pub(crate) fn key_of(file: &Path) -> Option<OwnedKey> {
    let bytes = std::fs::read(file).ok()?;
    let id = crypto::vault_id(&bytes).ok()?;
    Some(OwnedKey {
        service: key_service(&id),
        account: key_account(file),
    })
}

/// A vault key in the credential store, and the account it has when this vault file made it.
#[derive(Debug)]
pub(crate) struct OwnedKey {
    service: String,
    account: String,
}

/// Deletes `key` from the system credential store on a thread of its own, since the store can
/// block on a prompt, unless a vault file at another path made it. For a profile that is gone
/// with its vault file.
pub(crate) fn delete_key_later(key: OwnedKey) {
    let spawned = std::thread::Builder::new()
        .name("elaris-password-key".to_owned())
        .spawn(move || {
            if let Err(error) = delete_owned_key(&Credentials::system(), &key) {
                elaris_core::log::warn!("storage", "cannot delete a password key: {error}");
            }
        });
    if let Err(error) = spawned {
        elaris_core::log::warn!("storage", "cannot delete a password key: {error}");
    }
}

/// Deletes `key` if this vault file made it, or a build that didn't record whose it is. A key
/// another file made belongs to the profile this one was copied from, which still needs it.
fn delete_owned_key(credentials: &Credentials, key: &OwnedKey) -> Result<(), CredentialError> {
    let Some(stored) = credentials.read(&key.service)? else {
        return Ok(());
    };
    let account = stored.account().to_owned();
    drop(stored);
    if account == key.account || account == KEY_ACCOUNT {
        credentials.delete(&key.service)
    } else {
        elaris_core::log::info!(
            "storage",
            "kept the password key of the profile these saved passwords were copied from"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PasswordStatus {
    /// Not opened yet.
    Closed,
    /// The service thread is reading the key and the file.
    Opening,
    /// The vault is in memory and changes are saved.
    Ready,
    /// The vault can't be opened now, for the reason given: the credential store is locked,
    /// refused or failed. [`PasswordService::retry`] tries again.
    Unavailable(String),
    /// The file can't be read as saved passwords, for the reason given: its key is gone, it is
    /// damaged or a newer Elaris wrote it. Only [`PasswordService::clear`] makes saving work again.
    Unreadable(String),
    /// Another Elaris has this profile's saved passwords open.
    InUse,
}

impl PasswordStatus {
    /// Why changes are refused, for anything but [`PasswordStatus::Ready`].
    fn refusal(&self) -> String {
        match self {
            Self::Closed | Self::Opening => "the saved passwords aren't open".to_owned(),
            Self::Ready => String::new(),
            Self::Unavailable(reason) | Self::Unreadable(reason) => reason.clone(),
            Self::InUse => IN_USE.to_owned(),
        }
    }
}

const IN_USE: &str = "another Elaris has these saved passwords open";

/// What became of a change or clear once the service thread is done with it: `Err` says why
/// nothing was saved.
pub(crate) type Reply = Arc<OnceLock<Result<(), String>>>;

type Change = Box<dyn FnOnce(&mut Vault) + Send>;

enum Command {
    Open,
    OpenIfSaved,
    Change(Change, Reply),
    Clear(Reply),
    /// Answers once the commands before it are done; only tests wait for it.
    #[cfg(test)]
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
    credentials: Credentials,
    /// Refuses a store that doesn't outlive the process; only tests turn this off.
    persistent_only: bool,
}

impl PasswordService {
    /// A service whose vault opens only over a store that keeps the key between launches:
    /// [`Credentials::system`] hands headless runs an in-memory store, and a file sealed with a
    /// key that is gone at exit could never be opened again.
    pub(crate) fn new(file: PathBuf, credentials: Credentials) -> Arc<Self> {
        crate::platform::protected_memory::seal_with_protected_key();
        Self::build(file, credentials, true)
    }

    /// A service over a test's in-memory store.
    #[cfg(test)]
    pub(crate) fn with_memory_store(file: PathBuf, credentials: Credentials) -> Arc<Self> {
        Self::build(file, credentials, false)
    }

    fn build(file: PathBuf, credentials: Credentials, persistent_only: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new(State {
                status: PasswordStatus::Closed,
                vault: Vault::default(),
                revision: 0,
            })),
            commands: Mutex::new(None),
            file,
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

    /// Opens the vault on the service thread if a vault file exists, so a site's saved logins can
    /// show; without one there is nothing to show and the credential store isn't asked. Does
    /// nothing unless the vault is closed.
    pub(crate) fn open_if_saved(&self) {
        if lock(&self.state).status == PasswordStatus::Closed {
            self.send(Command::OpenIfSaved);
        }
    }

    /// Opens the vault again after it couldn't be: the credential store may be unlocked now, or
    /// the other Elaris gone.
    pub(crate) fn retry(&self) {
        {
            let mut state = lock(&self.state);
            if matches!(
                state.status,
                PasswordStatus::Closed | PasswordStatus::Opening | PasswordStatus::Ready
            ) {
                return;
            }
            state.status = PasswordStatus::Closed;
        }
        self.open();
    }

    pub(crate) fn status(&self) -> PasswordStatus {
        lock(&self.state).status.clone()
    }

    /// Counts changes to the status and the vault, so windows know when to redraw.
    pub(crate) fn revision(&self) -> u64 {
        lock(&self.state).revision
    }

    /// Reads the vault; `None` unless it is [`PasswordStatus::Ready`].
    pub(crate) fn read<R>(&self, f: impl FnOnce(&Vault) -> R) -> Option<R> {
        let state = lock(&self.state);
        (state.status == PasswordStatus::Ready).then(|| f(&state.vault))
    }

    /// Opens the vault if needed, then on the service thread applies `f`, wakes every window and
    /// writes the encrypted file. Refused unless the vault opens [`PasswordStatus::Ready`]; a
    /// failed write takes the change back. The reply says which.
    pub(crate) fn change(&self, f: impl FnOnce(&mut Vault) + Send + 'static) -> Reply {
        let reply = Reply::default();
        self.open();
        self.send(Command::Change(Box::new(f), Arc::clone(&reply)));
        reply
    }

    /// Removes every saved login, whether or not the vault opens: deletes the file, its key and
    /// any temporary file an interrupted write left, and starts an empty vault that a new key will
    /// seal. An undo from before puts nothing back. The reply says whether the file went.
    pub(crate) fn clear(&self) -> Reply {
        let reply = Reply::default();
        self.send(Command::Clear(Arc::clone(&reply)));
        reply
    }

    /// Blocks until the commands queued so far are done. Only tests wait without a bound;
    /// quitting uses [`flush_all_on_quit`].
    #[cfg(test)]
    pub(crate) fn flush(&self) {
        let Some(commands) = lock(&self.commands).clone() else {
            return;
        };
        let (done, wait) = mpsc::channel();
        if commands.send(Command::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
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
                    let reason = format!("the password service can't start: {error}");
                    answer(&command, Err(reason.clone()));
                    set_status(&self.state, PasswordStatus::Unavailable(reason));
                    return;
                }
            }
        }
        let writes = matches!(command, Command::Change(..) | Command::Clear(_));
        if writes {
            pending().start();
        }
        let sent = match commands.as_ref() {
            Some(sender) => sender.send(command).map_err(|error| error.0),
            None => Err(command),
        };
        drop(commands);
        if let Err(command) = sent {
            if writes {
                pending().finish();
            }
            let reason = "the password service stopped".to_owned();
            answer(&command, Err(reason.clone()));
            set_status(&self.state, PasswordStatus::Unavailable(reason));
        }
    }

    fn spawn(&self) -> io::Result<Sender<Command>> {
        let (sender, receiver) = mpsc::channel();
        let worker = Worker {
            state: Arc::clone(&self.state),
            file: self.file.clone(),
            credentials: self.credentials.clone(),
            persistent_only: self.persistent_only,
            key: None,
            lock: None,
        };
        std::thread::Builder::new()
            .name("elaris-passwords".to_owned())
            .spawn(move || worker.run(receiver))?;
        Ok(sender)
    }
}

/// Waits, once for the whole app, for every profile's queued password writes, including those of
/// profiles whose windows closed earlier: no longer than storage's timeout, since a service thread
/// can be stuck behind a keyring prompt. Later calls, as each window quits, wait for the same
/// deadline rather than a fresh one.
pub(crate) fn flush_all_on_quit() -> Result<(), String> {
    static DEADLINE: OnceLock<Instant> = OnceLock::new();
    let deadline = *DEADLINE.get_or_init(|| Instant::now() + STORAGE_FLUSH_TIMEOUT);
    if pending().wait_until(deadline) {
        Ok(())
    } else {
        Err("password writes were still pending when quitting".to_owned())
    }
}

/// Counts changes and clears queued on any service and not yet done.
#[derive(Default)]
struct Pending {
    count: Mutex<usize>,
    done: Condvar,
}

impl Pending {
    fn start(&self) {
        *lock(&self.count) += 1;
    }

    fn finish(&self) {
        let mut count = lock(&self.count);
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.done.notify_all();
        }
    }

    /// Whether every write finished by `deadline`.
    fn wait_until(&self, deadline: Instant) -> bool {
        let mut count = lock(&self.count);
        while *count > 0 {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            count = self
                .done
                .wait_timeout(count, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

fn pending() -> &'static Pending {
    static PENDING: OnceLock<Pending> = OnceLock::new();
    PENDING.get_or_init(Pending::default)
}

fn answer(command: &Command, result: Result<(), String>) {
    if let Command::Change(_, reply) | Command::Clear(reply) = command {
        let _ = reply.set(result);
    }
}

/// The open vault's key, sealed, and the id that names it.
struct VaultKey {
    id: VaultId,
    key: Sealed,
}

impl VaultKey {
    fn key(&self) -> Option<Zeroizing<[u8; 32]>> {
        key_from(&self.key.unseal())
    }
}

/// Why the vault didn't open.
enum Failure {
    Unavailable(String),
    Unreadable(String),
    InUse,
}

impl Failure {
    fn status(self) -> PasswordStatus {
        match self {
            Self::Unavailable(reason) => PasswordStatus::Unavailable(reason),
            Self::Unreadable(reason) => PasswordStatus::Unreadable(reason),
            Self::InUse => PasswordStatus::InUse,
        }
    }

    fn reason(&self) -> String {
        match self {
            Self::Unavailable(reason) | Self::Unreadable(reason) => reason.clone(),
            Self::InUse => IN_USE.to_owned(),
        }
    }
}

/// The service thread's side: the only place the key, the credential store and the file are used.
struct Worker {
    state: Arc<Mutex<State>>,
    file: PathBuf,
    credentials: Credentials,
    persistent_only: bool,
    key: Option<VaultKey>,
    /// The lock beside the file, held while this thread runs.
    lock: Option<File>,
}

impl Worker {
    fn run(mut self, commands: Receiver<Command>) {
        for command in commands {
            match command {
                Command::Open => self.open(),
                Command::OpenIfSaved => self.open_if_saved(),
                Command::Change(change, reply) => {
                    let _ = reply.set(self.change(change));
                    pending().finish();
                }
                Command::Clear(reply) => {
                    let _ = reply.set(self.clear());
                    pending().finish();
                }
                #[cfg(test)]
                Command::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    }

    fn open_if_saved(&mut self) {
        {
            let mut state = lock(&self.state);
            if state.status != PasswordStatus::Closed || !self.file.exists() {
                return;
            }
            state.status = PasswordStatus::Opening;
            state.revision += 1;
        }
        crate::engine::wake_all_windows();
        self.open();
    }

    fn open(&mut self) {
        match self.load() {
            Ok((vault, key)) => {
                self.key = key;
                let mut state = lock(&self.state);
                // A clear while the vault was closed already counted; keep its generation.
                let generation = state.vault.generation();
                state.vault = vault.following(generation);
                state.status = PasswordStatus::Ready;
                state.revision += 1;
                drop(state);
                crate::engine::wake_all_windows();
            }
            Err(failure) => {
                elaris_core::log::warn!(
                    "storage",
                    "saved passwords are unavailable: {}",
                    failure.reason()
                );
                set_status(&self.state, failure.status());
            }
        }
    }

    fn load(&mut self) -> Result<(Vault, Option<VaultKey>), Failure> {
        if self.persistent_only && !self.credentials.is_persistent() {
            return Err(Failure::Unavailable(
                "the system keyring is not available in this session".to_owned(),
            ));
        }
        self.take_lock()?;
        self.remove_temp_files();
        let bytes = match std::fs::read(&self.file) {
            Ok(bytes) => bytes,
            // Nothing saved yet: the first write makes a vault id and key.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Vault::default(), None));
            }
            Err(error) => {
                return Err(Failure::Unavailable(format!(
                    "the saved passwords file can't be read: {error}"
                )));
            }
        };
        let id =
            crypto::vault_id(&bytes).map_err(|error| Failure::Unreadable(error.to_string()))?;
        let stored = self
            .credentials
            .read(&key_service(&id))
            .map_err(|error| store_failure(&error))?;
        let stored = stored.ok_or_else(|| {
            Failure::Unreadable(
                "the key for the saved passwords is missing from the credential store".to_owned(),
            )
        })?;
        let key = key_from(stored.secret()).ok_or_else(|| {
            Failure::Unreadable(
                "the key for the saved passwords in the credential store is damaged".to_owned(),
            )
        })?;
        drop(stored);
        let plaintext =
            crypto::open(&key, &bytes).map_err(|error| Failure::Unreadable(error.to_string()))?;
        let vault =
            Vault::decode(&plaintext).map_err(|error| Failure::Unreadable(error.to_string()))?;
        let key = VaultKey {
            id,
            key: Sealed::seal(&key[..]),
        };
        Ok((vault, Some(key)))
    }

    /// Takes the lock beside the file, waiting a moment for a closing service of the same
    /// profile to let go of it.
    fn take_lock(&mut self) -> Result<(), Failure> {
        if self.lock.is_some() {
            return Ok(());
        }
        let path = self.file.with_extension("lock");
        let file = open_lock_file(&path).map_err(|error| {
            Failure::Unavailable(format!("the saved passwords can't be locked: {error}"))
        })?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(std::fs::TryLockError::WouldBlock) => return Err(Failure::InUse),
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(Failure::Unavailable(format!(
                        "the saved passwords can't be locked: {error}"
                    )));
                }
            }
        }
        self.lock = Some(file);
        Ok(())
    }

    /// Removes the temporary files an interrupted write left beside the vault file. Only while
    /// holding the lock, so no other process is writing one.
    fn remove_temp_files(&self) {
        let Some(dir) = self.file.parent() else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let prefix = format!(".{TEMP_PREFIX}-");
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(&prefix) && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn change(&mut self, change: Change) -> Result<(), String> {
        let status = lock(&self.state).status.clone();
        if status != PasswordStatus::Ready {
            return Err(status.refusal());
        }
        let made_key = self.key.is_none();
        if made_key {
            let id = crypto::generate_vault_id();
            let key = crypto::generate_key();
            if let Err(error) =
                self.credentials
                    .write(&key_service(&id), &key_account(&self.file), &key[..])
            {
                elaris_core::log::warn!("storage", "cannot store the password key: {error}");
                return Err(format!("the key can't be stored: {error}"));
            }
            self.key = Some(VaultKey {
                id,
                key: Sealed::seal(&key[..]),
            });
        }
        let (previous, plaintext) = {
            let mut state = lock(&self.state);
            let previous = state.vault.clone();
            change(&mut state.vault);
            state.revision += 1;
            (previous, state.vault.encode())
        };
        crate::engine::wake_all_windows();
        let vault_key = self.key.as_ref().expect("key made above");
        let Some(key) = vault_key.key() else {
            return Err("the key in memory is damaged".to_owned());
        };
        let sealed = crypto::seal(&key, &vault_key.id, &plaintext);
        drop((key, plaintext));
        if let Err(error) = write_private_atomic(&self.file, &sealed, TEMP_PREFIX) {
            elaris_core::log::error!("storage", "cannot save passwords: {error}");
            // The vault shows what the file holds: the change is taken back.
            {
                let mut state = lock(&self.state);
                state.vault = previous;
                state.revision += 1;
            }
            crate::engine::wake_all_windows();
            if made_key && let Some(made) = self.key.take() {
                let _ = self.credentials.delete(&key_service(&made.id));
            }
            return Err(format!(
                "the saved passwords file can't be written: {error}"
            ));
        }
        Ok(())
    }

    fn clear(&mut self) -> Result<(), String> {
        if let Err(failure) = self.take_lock() {
            return Err(failure.reason());
        }
        let mut ids = Vec::new();
        if let Some(key) = &self.key {
            ids.push(key.id);
        }
        match std::fs::read(&self.file) {
            Ok(bytes) => {
                if let Ok(id) = crypto::vault_id(&bytes)
                    && !ids.contains(&id)
                {
                    ids.push(id);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("the saved passwords file can't be read: {error}"));
            }
        }
        // The file first: once it is gone, no key opens anything here.
        match std::fs::remove_file(&self.file) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "the saved passwords file can't be removed: {error}"
                ));
            }
        }
        self.remove_temp_files();
        self.key = None;
        for id in ids {
            let key = OwnedKey {
                service: key_service(&id),
                account: key_account(&self.file),
            };
            if let Err(error) = delete_owned_key(&self.credentials, &key) {
                elaris_core::log::warn!("storage", "cannot delete the old password key: {error}");
            }
        }
        {
            let mut state = lock(&self.state);
            state.vault = state.vault.cleared();
            if matches!(
                state.status,
                PasswordStatus::Unavailable(_) | PasswordStatus::Unreadable(_)
            ) {
                // Nothing is left to fail on; the next open finds no file.
                state.status = PasswordStatus::Closed;
            }
            state.revision += 1;
        }
        crate::engine::wake_all_windows();
        Ok(())
    }
}

/// How a credential store error leaves the vault: one the store may not give again, such as a
/// declined prompt or a locked store, makes it unavailable for now.
fn store_failure(error: &CredentialError) -> Failure {
    Failure::Unavailable(error.to_string())
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn key_from(secret: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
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
