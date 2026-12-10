// SPDX-License-Identifier: GPL-3.0-only

//! The data behind `chrome.storage`: what each extension has stored, and the rules that decide what a call may do.
//!
//! This is the authoritative copy. The engine's renderers hold none of it: they turn a call into a request, the browser
//! process hands the request here, and what comes back says what to return and which `onChanged` events to fire. So the
//! engine side can be replaced without touching an extension's data, and nothing a renderer says can reach another
//! extension's or skip a rule.
//!
//! `local` is kept on disk, one file per extension, written whole through a temporary file so a reader sees all of a
//! write or none of it. `session` lives in memory only and is cleared whenever the extension is unloaded. Nothing here
//! implements `sync` or `managed`; a request for either is refused as an unknown area.
//!
//! The rules follow Chromium's (`chrome.storage` in `extensions/browser/api/storage`), checked against Chrome for
//! Testing 159 with `tools/extension-compat/storage_probe.py`: a stored value is JSON, a key costs its UTF-8 length plus
//! its value's compact JSON length, `local` fails a write that would take its total past 10 MiB, and a change that
//! alters nothing is not reported.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Chromium's `QUOTA_BYTES` for `local` and `session`.
pub const QUOTA_BYTES: usize = 10_485_760;

const FORMAT_VERSION: u32 = 1;
const FILE_NAME: &str = "local.json";

// What Chromium says, word for word, so an extension that matches on a message keeps working.
const QUOTA_EXCEEDED: &str = "Resource::kQuotaBytes quota exceeded";
const SESSION_QUOTA_EXCEEDED: &str =
    "Session storage quota bytes exceeded. Values were not stored.";
const NOT_ALLOWED: &str = "Access to storage is not allowed from this context.";
const CANNOT_SET_ACCESS_LEVEL: &str = "Context cannot set the storage access level";

/// The areas that exist. `sync` and `managed` do not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Local,
    Session,
}

impl Area {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "local" => Some(Self::Local),
            "session" => Some(Self::Session),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Session => "session",
        }
    }
}

/// Who may use an area. Chromium's defaults: `local` is open to content scripts, `session` is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccessLevel {
    #[serde(rename = "TRUSTED_CONTEXTS")]
    TrustedContexts,
    #[serde(rename = "TRUSTED_AND_UNTRUSTED_CONTEXTS")]
    TrustedAndUntrustedContexts,
}

impl AccessLevel {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "TRUSTED_CONTEXTS" => Some(Self::TrustedContexts),
            "TRUSTED_AND_UNTRUSTED_CONTEXTS" => Some(Self::TrustedAndUntrustedContexts),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TrustedContexts => "TRUSTED_CONTEXTS",
            Self::TrustedAndUntrustedContexts => "TRUSTED_AND_UNTRUSTED_CONTEXTS",
        }
    }

    fn default_for(area: Area) -> Self {
        match area {
            Area::Local => Self::TrustedAndUntrustedContexts,
            Area::Session => Self::TrustedContexts,
        }
    }
}

/// What an extension's `manifest.json` and the user's grants allow it. Set by the browser when the extension is
/// registered; nothing a request says changes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// The `storage` permission is granted. Without it nothing here answers.
    pub storage: bool,
    /// `unlimitedStorage`: `local` has no quota.
    pub unlimited: bool,
}

/// One call, as the browser process hands it over. The renderer has already checked what it can; every field is checked
/// again here, because the renderer is not trusted.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub area: Area,
    /// Whether the call is from a context of the extension itself (a page or its worker) and not a content script.
    pub trusted: bool,
    pub operation: Operation,
}

#[derive(Debug, PartialEq)]
pub enum Operation {
    /// `None` is every key.
    Get(Option<Vec<String>>),
    /// The defaults object: each key's value if it has one, its default if not.
    GetWithDefaults(BTreeMap<String, Value>),
    GetKeys,
    GetBytesInUse(Option<Vec<String>>),
    Set(BTreeMap<String, Value>),
    Remove(Vec<String>),
    Clear,
    SetAccessLevel(AccessLevel),
}

/// What changed for one key. A key that did not exist has no `old`; one that was removed has no `new`.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub old: Option<Value>,
    pub new: Option<Value>,
}

/// What a call did: the value it returns, and the changes it made, for `onChanged`.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub value: Value,
    pub changes: BTreeMap<String, Change>,
    /// The area's access level when the call ran, which decides which contexts hear of the changes.
    pub access: AccessLevel,
}

impl Outcome {
    /// The answer as the JSON the browser process carries back: `{"ok": value, "changes": {...}, "access": "..."}`.
    pub fn to_json(&self) -> Value {
        let mut changes = Map::new();
        for (key, change) in &self.changes {
            let mut entry = Map::new();
            if let Some(old) = &change.old {
                entry.insert("oldValue".into(), old.clone());
            }
            if let Some(new) = &change.new {
                entry.insert("newValue".into(), new.clone());
            }
            changes.insert(key.clone(), Value::Object(entry));
        }
        json!({ "ok": self.value, "changes": changes, "access": self.access.name() })
    }
}

/// The extension's data, per area.
struct Data {
    local: BTreeMap<String, Value>,
    session: BTreeMap<String, Value>,
    local_access: AccessLevel,
    session_access: AccessLevel,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    items: BTreeMap<String, Value>,
    #[serde(default)]
    local_access: Option<AccessLevel>,
    #[serde(default)]
    session_access: Option<AccessLevel>,
}

#[derive(Default)]
struct Inner {
    /// Where `local` is kept, one directory per extension. None keeps everything in memory.
    root: Option<PathBuf>,
    extensions: HashMap<String, Data>,
    policies: HashMap<String, Policy>,
}

/// The store. Cheap to clone: every clone is the same data, so the browser can hand one to the engine and keep one.
#[derive(Clone, Default)]
pub struct Storage {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Storage")
    }
}

impl Storage {
    /// A store that keeps `local` under `root`, one directory per extension.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_root(Some(root.into()))
    }

    /// A store that keeps nothing on disk.
    pub fn in_memory() -> Self {
        Self::with_root(None)
    }

    fn with_root(root: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                root,
                ..Inner::default()
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while the lock was held leaves data that was valid at every step, so it is still usable.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Says what the extension may do. Call when it is registered, and again whenever its grants change.
    pub fn set_policy(&self, extension: &str, policy: Policy) {
        self.lock().policies.insert(extension.to_owned(), policy);
    }

    /// The extension was unloaded (disabled, reloaded, updated or removed): its `session` is cleared, its `local` is
    /// kept. Chromium clears `session` for every unload.
    pub fn end_session(&self, extension: &str) {
        let mut inner = self.lock();
        if let Some(data) = inner.extensions.get_mut(extension) {
            data.session.clear();
        }
    }

    /// The extension was removed: everything of it goes, `local` from disk too.
    pub fn remove(&self, extension: &str) -> std::io::Result<()> {
        let mut inner = self.lock();
        inner.extensions.remove(extension);
        inner.policies.remove(extension);
        match directory(&inner, extension) {
            Some(path) => match fs::remove_dir_all(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            None => Ok(()),
        }
    }

    /// Answers one call from `extension`, as the JSON text the browser process sends back: `{"ok", "changes",
    /// "access"}` or `{"error"}`.
    pub fn handle_json(&self, extension: &str, request: &str) -> String {
        let answer = match parse_request(request) {
            Ok(request) => match self.handle(extension, &request) {
                Ok(outcome) => outcome.to_json(),
                Err(message) => json!({ "error": message }),
            },
            Err(message) => json!({ "error": message }),
        };
        answer.to_string()
    }

    /// Answers one call. The error is the message the extension's `lastError` or rejection carries.
    pub fn handle(&self, extension: &str, request: &Request) -> Result<Outcome, String> {
        let mut inner = self.lock();
        let policy = inner.policies.get(extension).copied().unwrap_or_default();
        if !policy.storage {
            return Err(NOT_ALLOWED.into());
        }
        load(&mut inner, extension)?;
        let unlimited = policy.unlimited;
        let root = inner.root.clone();
        let Some(data) = inner.extensions.get_mut(extension) else {
            return Err(NOT_ALLOWED.into());
        };
        let area = request.area;
        let access = match area {
            Area::Local => data.local_access,
            Area::Session => data.session_access,
        };
        // `setAccessLevel` is its own function in Chromium, which asks only whether the caller is the extension itself.
        let sets_level = matches!(request.operation, Operation::SetAccessLevel(_));
        if sets_level && !request.trusted {
            return Err(CANNOT_SET_ACCESS_LEVEL.into());
        }
        if !request.trusted && access == AccessLevel::TrustedContexts {
            return Err(NOT_ALLOWED.into());
        }
        let outcome = |value: Value, changes: BTreeMap<String, Change>| Outcome {
            value,
            changes,
            access,
        };
        let items = match area {
            Area::Local => &mut data.local,
            Area::Session => &mut data.session,
        };
        match &request.operation {
            Operation::Get(keys) => Ok(outcome(read(items, keys.as_deref()), BTreeMap::new())),
            Operation::GetWithDefaults(defaults) => {
                let merged: Map<String, Value> = defaults
                    .iter()
                    .map(|(key, default)| {
                        (
                            key.clone(),
                            items.get(key).cloned().unwrap_or_else(|| default.clone()),
                        )
                    })
                    .collect();
                Ok(outcome(Value::Object(merged), BTreeMap::new()))
            }
            Operation::GetKeys => Ok(outcome(
                Value::Array(items.keys().cloned().map(Value::String).collect()),
                BTreeMap::new(),
            )),
            Operation::GetBytesInUse(keys) => {
                let bytes: usize = match keys {
                    None => items.iter().map(|(key, value)| cost(key, value)).sum(),
                    Some(keys) => dedup(keys)
                        .filter_map(|key| items.get(key).map(|value| cost(key, value)))
                        .sum(),
                };
                Ok(outcome(json!(bytes), BTreeMap::new()))
            }
            Operation::Set(new_items) => {
                let used: usize = items.iter().map(|(key, value)| cost(key, value)).sum();
                let staged = new_items.iter().fold(used, |total, (key, value)| {
                    total - items.get(key).map_or(0, |old| cost(key, old)) + cost(key, value)
                });
                // `local` fails when the total goes past the quota, `session` when it reaches it.
                let over = match area {
                    Area::Local => !unlimited && staged > QUOTA_BYTES,
                    Area::Session => staged >= QUOTA_BYTES,
                };
                if over {
                    return Err(match area {
                        Area::Local => QUOTA_EXCEEDED,
                        Area::Session => SESSION_QUOTA_EXCEEDED,
                    }
                    .into());
                }
                let mut changes = BTreeMap::new();
                for (key, new) in new_items {
                    let old = items.insert(key.clone(), new.clone());
                    if old.as_ref() != Some(new) {
                        changes.insert(
                            key.clone(),
                            Change {
                                old: old.clone(),
                                new: Some(new.clone()),
                            },
                        );
                    }
                }
                persist_or_undo(area, root.as_deref(), extension, data, &changes)?;
                Ok(outcome(Value::Null, changes))
            }
            Operation::Remove(keys) => {
                let mut changes = BTreeMap::new();
                for key in dedup(keys) {
                    if let Some(old) = items.remove(key) {
                        changes.insert(
                            key.clone(),
                            Change {
                                old: Some(old),
                                new: None,
                            },
                        );
                    }
                }
                persist_or_undo(area, root.as_deref(), extension, data, &changes)?;
                Ok(outcome(Value::Null, changes))
            }
            Operation::Clear => {
                let changes: BTreeMap<String, Change> = std::mem::take(items)
                    .into_iter()
                    .map(|(key, old)| {
                        (
                            key,
                            Change {
                                old: Some(old),
                                new: None,
                            },
                        )
                    })
                    .collect();
                persist_or_undo(area, root.as_deref(), extension, data, &changes)?;
                Ok(outcome(Value::Null, changes))
            }
            Operation::SetAccessLevel(level) => {
                if !request.trusted {
                    return Err(CANNOT_SET_ACCESS_LEVEL.into());
                }
                let previous = match area {
                    Area::Local => std::mem::replace(&mut data.local_access, *level),
                    Area::Session => std::mem::replace(&mut data.session_access, *level),
                };
                if let Err(error) = write(root.as_deref(), extension, data) {
                    match area {
                        Area::Local => data.local_access = previous,
                        Area::Session => data.session_access = previous,
                    }
                    return Err(error);
                }
                Ok(Outcome {
                    value: Value::Null,
                    changes: BTreeMap::new(),
                    access: *level,
                })
            }
        }
    }
}

fn read(items: &BTreeMap<String, Value>, keys: Option<&[String]>) -> Value {
    let picked: Map<String, Value> = match keys {
        None => items.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(keys) => dedup(keys)
            .filter_map(|key| items.get(key).map(|value| (key.clone(), value.clone())))
            .collect(),
    };
    Value::Object(picked)
}

fn dedup(keys: &[String]) -> impl Iterator<Item = &String> {
    let mut seen = std::collections::HashSet::new();
    keys.iter().filter(move |key| seen.insert(key.as_str()))
}

/// What a key costs against the quota: its UTF-8 length and its value's compact JSON length.
fn cost(key: &str, value: &Value) -> usize {
    key.len() + value.to_string().len()
}

/// `local` is written after a change; if that fails the change is taken back, so what is held is what is on disk.
fn persist_or_undo(
    area: Area,
    root: Option<&Path>,
    extension: &str,
    data: &mut Data,
    changes: &BTreeMap<String, Change>,
) -> Result<(), String> {
    if area != Area::Local || changes.is_empty() {
        return Ok(());
    }
    write(root, extension, data).inspect_err(|_| {
        for (key, change) in changes {
            match &change.old {
                Some(old) => data.local.insert(key.clone(), old.clone()),
                None => data.local.remove(key),
            };
        }
    })
}

/// Extension ids are 32 letters `a` to `p`; anything else could name a path outside the store.
fn directory(inner: &Inner, extension: &str) -> Option<PathBuf> {
    let valid =
        extension.len() == 32 && extension.bytes().all(|byte| (b'a'..=b'p').contains(&byte));
    valid.then(|| inner.root.as_ref().map(|root| root.join(extension)))?
}

/// Reads an extension's data the first time it is asked for. A file that cannot be read as storage is moved aside, not
/// deleted, and the extension starts empty.
fn load(inner: &mut Inner, extension: &str) -> Result<(), String> {
    if inner.extensions.contains_key(extension) {
        return Ok(());
    }
    let mut data = Data {
        local: BTreeMap::new(),
        session: BTreeMap::new(),
        local_access: AccessLevel::default_for(Area::Local),
        session_access: AccessLevel::default_for(Area::Session),
    };
    if inner.root.is_some() {
        let dir = directory(inner, extension).ok_or_else(|| NOT_ALLOWED.to_owned())?;
        let path = dir.join(FILE_NAME);
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<File>(&bytes) {
                Ok(file) if file.version == FORMAT_VERSION => {
                    data.local = file.items;
                    data.local_access = file.local_access.unwrap_or(data.local_access);
                    data.session_access = file.session_access.unwrap_or(data.session_access);
                }
                _ => {
                    let aside = path.with_extension(format!("unreadable-{}", std::process::id()));
                    fs::rename(&path, aside).map_err(|error| error.to_string())?;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    inner.extensions.insert(extension.to_owned(), data);
    Ok(())
}

/// Writes the extension's `local` data and access levels, whole, through a temporary file: the new contents are
/// flushed to disk, then renamed over the old, so the file is always one or the other.
fn write(root: Option<&Path>, extension: &str, data: &Data) -> Result<(), String> {
    let Some(root) = root else {
        return Ok(());
    };
    let dir = root.join(extension);
    let file = File {
        version: FORMAT_VERSION,
        items: data.local.clone(),
        local_access: Some(data.local_access),
        session_access: Some(data.session_access),
    };
    let bytes = serde_json::to_vec(&file).map_err(|error| error.to_string())?;
    let created = !dir.exists();
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let temporary = dir.join(format!("{FILE_NAME}.tmp"));
    let result = (|| {
        let mut out = fs::File::create(&temporary)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
        fs::rename(&temporary, dir.join(FILE_NAME))?;
        // The rename itself is made durable by flushing the directory, where the platform allows it.
        sync_directory(&dir);
        // A new directory is itself an entry of its parent, which is flushed too.
        if created {
            sync_directory(root);
        }
        Ok::<(), std::io::Error>(())
    })();
    result.map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.to_string()
    })
}

fn sync_directory(path: &Path) {
    if let Ok(directory) = fs::File::open(path) {
        let _ = directory.sync_all();
    }
}

/// Reads the JSON a renderer sent. A shape that is not exactly a request is an error and does nothing.
pub fn parse_request(text: &str) -> Result<Request, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| "Malformed storage request.".to_owned())?;
    let object = value.as_object().ok_or("Malformed storage request.")?;
    let area = object
        .get("area")
        .and_then(Value::as_str)
        .and_then(Area::parse)
        .ok_or("Unknown storage area.")?;
    let trusted = object
        .get("trusted")
        .and_then(Value::as_bool)
        .ok_or("Malformed storage request.")?;
    let operation = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or("Malformed storage request.")?;
    let keys = |name: &str| -> Result<Option<Vec<String>>, String> {
        match object.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(list)) => list
                .iter()
                .map(|key| key.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .map(Some)
                .ok_or_else(|| "Malformed storage request.".into()),
            Some(_) => Err("Malformed storage request.".into()),
        }
    };
    let map = |name: &str| -> Result<BTreeMap<String, Value>, String> {
        match object.get(name) {
            Some(Value::Object(map)) => {
                Ok(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            }
            _ => Err("Malformed storage request.".into()),
        }
    };
    let operation = match operation {
        "get" => Operation::Get(keys("keys")?),
        "getWithDefaults" => Operation::GetWithDefaults(map("defaults")?),
        "getKeys" => Operation::GetKeys,
        "getBytesInUse" => Operation::GetBytesInUse(keys("keys")?),
        "set" => Operation::Set(map("items")?),
        "remove" => Operation::Remove(keys("keys")?.ok_or("Malformed storage request.")?),
        "clear" => Operation::Clear,
        "setAccessLevel" => Operation::SetAccessLevel(
            object
                .get("level")
                .and_then(Value::as_str)
                .and_then(AccessLevel::parse)
                .ok_or("Malformed storage request.")?,
        ),
        _ => return Err("Unknown storage operation.".into()),
    };
    Ok(Request {
        area,
        trusted,
        operation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abcdefghijklmnopabcdefghijklmnop";
    const OTHER: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";

    fn store() -> Storage {
        let storage = Storage::in_memory();
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        storage
    }

    fn call(
        storage: &Storage,
        area: Area,
        trusted: bool,
        operation: Operation,
    ) -> Result<Outcome, String> {
        storage.handle(
            ID,
            &Request {
                area,
                trusted,
                operation,
            },
        )
    }

    fn set(storage: &Storage, area: Area, items: &[(&str, Value)]) -> Result<Outcome, String> {
        call(
            storage,
            area,
            true,
            Operation::Set(
                items
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), value.clone()))
                    .collect(),
            ),
        )
    }

    fn all(storage: &Storage, area: Area) -> Value {
        call(storage, area, true, Operation::Get(None))
            .unwrap()
            .value
    }

    #[test]
    fn what_is_set_can_be_read_back() {
        let storage = store();
        set(
            &storage,
            Area::Local,
            &[("a", json!(1)), ("b", json!({"c": [1, null]}))],
        )
        .unwrap();
        assert_eq!(
            all(&storage, Area::Local),
            json!({"a": 1, "b": {"c": [1, null]}})
        );
        let picked = call(
            &storage,
            Area::Local,
            true,
            Operation::Get(Some(vec!["a".into(), "zz".into(), "a".into()])),
        );
        assert_eq!(picked.unwrap().value, json!({"a": 1}));
        assert_eq!(
            call(&storage, Area::Local, true, Operation::GetKeys)
                .unwrap()
                .value,
            json!(["a", "b"])
        );
    }

    #[test]
    fn defaults_fill_only_the_keys_that_are_missing_and_an_empty_object_asks_for_nothing() {
        let storage = store();
        set(&storage, Area::Local, &[("a", json!(1))]).unwrap();
        let defaults = |pairs: &[(&str, Value)]| {
            Operation::GetWithDefaults(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.clone()))
                    .collect(),
            )
        };
        let value = call(
            &storage,
            Area::Local,
            true,
            defaults(&[("a", json!("d")), ("zz", json!("dz"))]),
        )
        .unwrap()
        .value;
        assert_eq!(value, json!({"a": 1, "zz": "dz"}));
        assert_eq!(
            call(&storage, Area::Local, true, defaults(&[]))
                .unwrap()
                .value,
            json!({})
        );
    }

    #[test]
    fn bytes_are_the_key_plus_the_compact_json_of_the_value() {
        let storage = store();
        set(
            &storage,
            Area::Local,
            &[("a", json!(1)), ("b", json!({"c": 2})), ("k y", json!(3))],
        )
        .unwrap();
        let bytes = |keys: Option<Vec<&str>>| {
            call(
                &storage,
                Area::Local,
                true,
                Operation::GetBytesInUse(keys.map(|k| k.into_iter().map(String::from).collect())),
            )
            .unwrap()
            .value
        };
        // The numbers Chrome for Testing 159 gave for the same data.
        assert_eq!(bytes(None), json!(14));
        assert_eq!(bytes(Some(vec!["a"])), json!(2));
        assert_eq!(bytes(Some(vec!["a", "b"])), json!(10));
        assert_eq!(bytes(Some(vec![])), json!(0));
        assert_eq!(bytes(Some(vec!["nope"])), json!(0));
        assert_eq!(bytes(Some(vec!["a", "a"])), json!(2));
        set(&storage, Area::Local, &[("é💥", json!(1))]).unwrap();
        assert_eq!(bytes(Some(vec!["é💥"])), json!(7));
    }

    #[test]
    fn a_change_is_reported_only_when_it_alters_something() {
        let storage = store();
        let changed = set(&storage, Area::Local, &[("ev", json!(1))]).unwrap();
        assert_eq!(
            changed.changes["ev"],
            Change {
                old: None,
                new: Some(json!(1))
            }
        );
        assert!(
            set(&storage, Area::Local, &[("ev", json!(1))])
                .unwrap()
                .changes
                .is_empty()
        );
        let changed = set(
            &storage,
            Area::Local,
            &[("ev", json!(2)), ("ev2", json!({"x": 1}))],
        )
        .unwrap();
        assert_eq!(
            changed.changes["ev"],
            Change {
                old: Some(json!(1)),
                new: Some(json!(2))
            }
        );
        assert!(
            set(&storage, Area::Local, &[("ev2", json!({"x": 1}))])
                .unwrap()
                .changes
                .is_empty()
        );

        let removed = call(
            &storage,
            Area::Local,
            true,
            Operation::Remove(vec!["ev".into(), "missing".into()]),
        )
        .unwrap();
        assert_eq!(removed.changes.len(), 1);
        assert_eq!(
            removed.changes["ev"],
            Change {
                old: Some(json!(2)),
                new: None
            }
        );
        assert!(
            call(
                &storage,
                Area::Local,
                true,
                Operation::Remove(vec!["missing".into()])
            )
            .unwrap()
            .changes
            .is_empty()
        );

        let cleared = call(&storage, Area::Local, true, Operation::Clear).unwrap();
        assert_eq!(cleared.changes.keys().collect::<Vec<_>>(), ["ev2"]);
        assert!(
            call(&storage, Area::Local, true, Operation::Clear)
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[test]
    fn the_wire_form_of_an_outcome_omits_what_a_change_does_not_have() {
        let storage = store();
        let first = set(&storage, Area::Local, &[("k", json!(1))]).unwrap();
        assert_eq!(first.to_json()["changes"], json!({"k": {"newValue": 1}}));
        let second = set(&storage, Area::Local, &[("k", json!(2))]).unwrap();
        assert_eq!(
            second.to_json()["changes"],
            json!({"k": {"oldValue": 1, "newValue": 2}})
        );
        let removed = call(
            &storage,
            Area::Local,
            true,
            Operation::Remove(vec!["k".into()]),
        )
        .unwrap();
        assert_eq!(removed.to_json()["changes"], json!({"k": {"oldValue": 2}}));
    }

    #[test]
    fn local_fails_a_write_that_passes_the_quota_and_stores_none_of_it() {
        let storage = store();
        let big = |len: usize| Value::String("x".repeat(len));
        // key "big" (3) + the value's two quotes + its text: exactly the quota is allowed, one more is not.
        assert!(set(&storage, Area::Local, &[("big", big(QUOTA_BYTES - 5))]).is_ok());
        let error = set(&storage, Area::Local, &[("big", big(QUOTA_BYTES - 4))]).unwrap_err();
        assert_eq!(error, "Resource::kQuotaBytes quota exceeded");
        assert_eq!(
            all(&storage, Area::Local)["big"].as_str().unwrap().len(),
            QUOTA_BYTES - 5
        );
        // Replacing a value counts what it frees, and a second key past the end fails whole.
        assert!(set(&storage, Area::Local, &[("big", big(10))]).is_ok());
        assert!(
            set(
                &storage,
                Area::Local,
                &[("a", json!(1)), ("b", big(QUOTA_BYTES))]
            )
            .is_err()
        );
        assert!(all(&storage, Area::Local).get("a").is_none());
    }

    #[test]
    fn unlimited_storage_lifts_the_local_quota_and_not_the_sessions() {
        let storage = store();
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: true,
            },
        );
        let big = Value::String("x".repeat(QUOTA_BYTES));
        assert!(set(&storage, Area::Local, &[("big", big.clone())]).is_ok());
        assert!(set(&storage, Area::Session, &[("big", big)]).is_err());
    }

    #[test]
    fn session_fails_when_the_total_reaches_the_quota() {
        let storage = store();
        let error = set(
            &storage,
            Area::Session,
            &[("big", Value::String("x".repeat(QUOTA_BYTES)))],
        )
        .unwrap_err();
        assert_eq!(
            error,
            "Session storage quota bytes exceeded. Values were not stored."
        );
        assert_eq!(all(&storage, Area::Session), json!({}));
        assert!(
            set(
                &storage,
                Area::Session,
                &[("big", Value::String("x".repeat(QUOTA_BYTES - 20)))]
            )
            .is_ok()
        );
    }

    #[test]
    fn session_is_for_trusted_contexts_until_told_otherwise_and_local_is_open() {
        let storage = store();
        set(&storage, Area::Session, &[("s", json!(1))]).unwrap();
        let denied = call(&storage, Area::Session, false, Operation::Get(None));
        assert_eq!(
            denied.unwrap_err(),
            "Access to storage is not allowed from this context."
        );
        assert!(call(&storage, Area::Local, false, Operation::Get(None)).is_ok());
        // A content script cannot change the level, even to what it would like.
        let refused = call(
            &storage,
            Area::Session,
            false,
            Operation::SetAccessLevel(AccessLevel::TrustedAndUntrustedContexts),
        );
        assert_eq!(
            refused.unwrap_err(),
            "Context cannot set the storage access level"
        );
        assert!(call(&storage, Area::Session, false, Operation::Get(None)).is_err());

        call(
            &storage,
            Area::Session,
            true,
            Operation::SetAccessLevel(AccessLevel::TrustedAndUntrustedContexts),
        )
        .unwrap();
        assert_eq!(
            call(&storage, Area::Session, false, Operation::Get(None))
                .unwrap()
                .value,
            json!({"s": 1})
        );
        call(
            &storage,
            Area::Local,
            true,
            Operation::SetAccessLevel(AccessLevel::TrustedContexts),
        )
        .unwrap();
        assert!(call(&storage, Area::Local, false, Operation::Get(None)).is_err());
    }

    #[test]
    fn nothing_answers_an_extension_without_the_permission_and_extensions_do_not_share_data() {
        let storage = store();
        set(&storage, Area::Local, &[("secret", json!("a"))]).unwrap();
        let request = Request {
            area: Area::Local,
            trusted: true,
            operation: Operation::Get(None),
        };
        assert!(storage.handle(OTHER, &request).is_err());
        storage.set_policy(
            OTHER,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        assert_eq!(storage.handle(OTHER, &request).unwrap().value, json!({}));
        storage.set_policy(ID, Policy::default());
        assert!(storage.handle(ID, &request).is_err());
    }

    #[test]
    fn session_is_cleared_when_the_extension_unloads_and_local_is_kept() {
        let storage = store();
        set(&storage, Area::Local, &[("l", json!(1))]).unwrap();
        set(&storage, Area::Session, &[("s", json!(1))]).unwrap();
        storage.end_session(ID);
        assert_eq!(all(&storage, Area::Session), json!({}));
        assert_eq!(all(&storage, Area::Local), json!({"l": 1}));
    }

    #[test]
    fn local_survives_a_restart_and_session_does_not() {
        let directory = tempfile::tempdir().unwrap();
        let policy = Policy {
            storage: true,
            unlimited: false,
        };
        {
            let storage = Storage::new(directory.path());
            storage.set_policy(ID, policy);
            set(&storage, Area::Local, &[("kept", json!({"n": [1, 2]}))]).unwrap();
            set(&storage, Area::Session, &[("gone", json!(1))]).unwrap();
            call(
                &storage,
                Area::Session,
                true,
                Operation::SetAccessLevel(AccessLevel::TrustedAndUntrustedContexts),
            )
            .unwrap();
        }
        let storage = Storage::new(directory.path());
        storage.set_policy(ID, policy);
        assert_eq!(all(&storage, Area::Local), json!({"kept": {"n": [1, 2]}}));
        assert_eq!(all(&storage, Area::Session), json!({}));
        // The level is kept with the data, and no temporary file is left behind.
        assert!(call(&storage, Area::Session, false, Operation::Get(None)).is_ok());
        let files: Vec<_> = fs::read_dir(directory.path().join(ID))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(files, ["local.json"]);
    }

    #[test]
    fn removing_an_extension_deletes_its_data_and_updating_does_not() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::new(directory.path());
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        set(&storage, Area::Local, &[("a", json!(1))]).unwrap();
        // An update unloads the extension: `end_session` only.
        storage.end_session(ID);
        assert!(directory.path().join(ID).join("local.json").exists());
        storage.remove(ID).unwrap();
        assert!(!directory.path().join(ID).exists());
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        assert_eq!(all(&storage, Area::Local), json!({}));
        storage.remove(ID).unwrap();
    }

    #[test]
    fn a_failed_write_is_taken_back() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::new(directory.path());
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        set(&storage, Area::Local, &[("a", json!(1))]).unwrap();
        // A file where the extension's directory should be makes the next write fail.
        fs::remove_dir_all(directory.path().join(ID)).unwrap();
        fs::write(directory.path().join(ID), b"in the way").unwrap();
        assert!(set(&storage, Area::Local, &[("a", json!(2)), ("b", json!(3))]).is_err());
        assert_eq!(all(&storage, Area::Local), json!({"a": 1}));
        assert!(call(&storage, Area::Local, true, Operation::Clear).is_err());
        assert_eq!(all(&storage, Area::Local), json!({"a": 1}));
    }

    #[test]
    fn a_file_that_is_not_storage_is_set_aside_not_deleted() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join(ID)).unwrap();
        fs::write(directory.path().join(ID).join("local.json"), b"{ not json").unwrap();
        let storage = Storage::new(directory.path());
        storage.set_policy(
            ID,
            Policy {
                storage: true,
                unlimited: false,
            },
        );
        assert_eq!(all(&storage, Area::Local), json!({}));
        let names: Vec<String> = fs::read_dir(directory.path().join(ID))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names
                .iter()
                .any(|name| name.starts_with("local.unreadable-")),
            "{names:?}"
        );
    }

    #[test]
    fn an_id_that_could_name_another_path_is_never_used_on_disk() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::new(directory.path());
        for id in [
            "../escape",
            "",
            "abc",
            "ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP",
            "a/b",
        ] {
            storage.set_policy(
                id,
                Policy {
                    storage: true,
                    unlimited: false,
                },
            );
            let request = Request {
                area: Area::Local,
                trusted: true,
                operation: Operation::Get(None),
            };
            assert!(storage.handle(id, &request).is_err(), "{id}");
        }
        assert!(fs::read_dir(directory.path()).unwrap().next().is_none());
    }

    #[test]
    fn requests_are_parsed_strictly() {
        let ok = |text: &str| parse_request(text);
        assert_eq!(
            ok(r#"{"area":"local","trusted":true,"op":"get","keys":null}"#)
                .unwrap()
                .operation,
            Operation::Get(None)
        );
        assert_eq!(
            ok(r#"{"area":"session","trusted":false,"op":"remove","keys":["a"]}"#)
                .unwrap()
                .operation,
            Operation::Remove(vec!["a".into()])
        );
        for bad in [
            "not json",
            "[]",
            r#"{"area":"sync","trusted":true,"op":"get"}"#,
            r#"{"area":"managed","trusted":true,"op":"get"}"#,
            r#"{"area":"local","op":"get"}"#,
            r#"{"area":"local","trusted":"yes","op":"get"}"#,
            r#"{"area":"local","trusted":true,"op":"explode"}"#,
            r#"{"area":"local","trusted":true,"op":"get","keys":[1]}"#,
            r#"{"area":"local","trusted":true,"op":"get","keys":"a"}"#,
            r#"{"area":"local","trusted":true,"op":"remove"}"#,
            r#"{"area":"local","trusted":true,"op":"set","items":[1]}"#,
            r#"{"area":"local","trusted":true,"op":"setAccessLevel","level":"NOPE"}"#,
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_json_answer_carries_an_error_as_a_message() {
        let storage = store();
        let answer: Value = serde_json::from_str(
            &storage.handle_json(ID, r#"{"area":"sync","trusted":true,"op":"get"}"#),
        )
        .unwrap();
        assert_eq!(answer, json!({"error": "Unknown storage area."}));
        let answer: Value = serde_json::from_str(&storage.handle_json(
            ID,
            r#"{"area":"local","trusted":true,"op":"set","items":{"a":1}}"#,
        ))
        .unwrap();
        assert_eq!(answer["ok"], Value::Null);
        assert_eq!(answer["changes"], json!({"a": {"newValue": 1}}));
        assert_eq!(answer["access"], json!("TRUSTED_AND_UNTRUSTED_CONTEXTS"));
    }
}
