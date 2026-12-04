// SPDX-License-Identifier: GPL-3.0-only

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

const SESSION_VERSION: u8 = 5;
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Session {
    version: u8,
    pub(crate) tabs: Vec<SessionTab>,
    pub(crate) active_tab: usize,
    /// Positions in `tabs`, kept in sidebar order. Missing fields in version 1 mean regular tabs.
    #[serde(default)]
    pub(crate) favourites: Vec<usize>,
    /// Positions in `tabs`, kept in sidebar order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pinned: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) split: Option<SessionSplit>,
    /// No tab is active: the window shows its blank page with every tab kept asleep or unseen.
    #[serde(default, skip_serializing_if = "is_showing_a_tab")]
    pub(crate) blank: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionSplit {
    pub(crate) left: usize,
    pub(crate) right: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) additional: Vec<usize>,
    /// Left pane share in ten-thousandths. The active tab may be outside this group.
    pub(crate) ratio: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionTab {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) favicon: Option<std::sync::Arc<SessionFavicon>>,
    /// Favourites and pinned tabs only. Sessions before version 5 pinned them where they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pinned_page: Option<PinnedPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) history: Option<SessionHistory>,
}

/// A tab's back and forward history as the bridge encoded it: the addresses of its pages, which any
/// Ladybird reads, then Ladybird's own state of each page, which only the revision that wrote it reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionHistory {
    engine: String,
    data: std::sync::Arc<str>,
}

impl SessionHistory {
    const ENGINE: &str = env!("ELARIS_LADYBIRD_COMMIT");

    pub(crate) fn new(data: std::sync::Arc<str>) -> Self {
        Self {
            engine: Self::ENGINE.into(),
            data,
        }
    }

    /// All of the history when this build's Ladybird wrote it, or else the addresses alone, which end
    /// at the first blank line.
    pub(crate) fn restorable(&self) -> Option<std::sync::Arc<str>> {
        if !Self::ENGINE.is_empty() && self.engine == Self::ENGINE {
            return Some(self.data.clone());
        }
        let end = self.data.find("\n\n")? + 2;
        Some(self.data[..end].into())
    }
}

/// The page a favourite or pinned tab was pinned on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PinnedPage {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) favicon: Option<std::sync::Arc<SessionFavicon>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionFavicon {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn new(tabs: Vec<SessionTab>, active_tab: usize) -> Self {
        Self::new_with_sections(tabs, active_tab, Vec::new(), Vec::new())
    }

    pub(crate) fn new_with_sections(
        tabs: Vec<SessionTab>,
        active_tab: usize,
        favourites: Vec<usize>,
        pinned: Vec<usize>,
    ) -> Self {
        Self {
            version: SESSION_VERSION,
            active_tab: if tabs.is_empty() {
                0
            } else {
                active_tab.min(tabs.len() - 1)
            },
            tabs,
            favourites,
            pinned,
            split: None,
            blank: false,
        }
    }

    pub(crate) fn section_at(&self, index: usize) -> crate::tab::TabSection {
        if self.favourites.contains(&index) {
            crate::tab::TabSection::Favourite
        } else if self.pinned.contains(&index) {
            crate::tab::TabSection::Pinned
        } else {
            crate::tab::TabSection::Regular
        }
    }

    pub(super) fn is_supported(&self) -> bool {
        matches!(self.version, 1..=SESSION_VERSION)
            && (self.tabs.is_empty() || self.active_tab < self.tabs.len())
            && self.split.as_ref().is_none_or(|split| {
                split.left < self.tabs.len()
                    && split.right < self.tabs.len()
                    && split.left != split.right
                    && split.ratio <= 10_000
                    && split
                        .additional
                        .iter()
                        .all(|index| *index < self.tabs.len())
                    && !split.additional.contains(&split.left)
                    && !split.additional.contains(&split.right)
            })
            && self.favourites.iter().all(|index| *index < self.tabs.len())
            && self.pinned.iter().all(|index| *index < self.tabs.len())
            && !self
                .favourites
                .iter()
                .any(|index| self.pinned.contains(index))
            && self.tabs.iter().all(|tab| {
                tab.favicon.as_deref().is_none_or(SessionFavicon::is_valid)
                    && tab.pinned_page.as_ref().is_none_or(|page| {
                        page.favicon.as_deref().is_none_or(SessionFavicon::is_valid)
                    })
            })
    }
}

impl SessionFavicon {
    fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && usize::try_from(self.width)
                .ok()
                .and_then(|width| {
                    usize::try_from(self.height)
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                })
                .and_then(|pixels| pixels.checked_mul(4))
                == Some(self.rgba.len())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionCollection {
    format: u8,
    #[serde(default = "restore_sessions_by_default")]
    restore_on_launch: bool,
    windows: Vec<Session>,
}

fn is_showing_a_tab(blank: &bool) -> bool {
    !blank
}

fn restore_sessions_by_default() -> bool {
    true
}

pub(super) fn load_sessions(path: &Path) -> io::Result<Option<Vec<Session>>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let sessions = if value.get("windows").is_some() {
        let collection: SessionCollection = serde_json::from_value(value)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if collection.format != 1 || !collection.restore_on_launch {
            return Ok(None);
        }
        collection.windows
    } else {
        // Version 1 through 4 single-window files remain valid and migrate on their next save.
        vec![
            serde_json::from_value(value)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        ]
    };
    Ok((!sessions.is_empty() && sessions.iter().all(Session::is_supported)).then_some(sessions))
}

pub(super) fn write_sessions_atomic(
    path: &Path,
    sessions: &[Session],
    restore_on_launch: bool,
) -> io::Result<()> {
    let collection = SessionCollection {
        format: 1,
        restore_on_launch,
        windows: sessions.to_vec(),
    };
    let bytes = serde_json::to_vec(&collection)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_private_atomic(path, &bytes, "session")
}

/// Replaces `path` with `bytes` in one rename, readable only by the user, syncing it to disk.
pub(super) fn write_private_atomic(path: &Path, bytes: &[u8], prefix: &str) -> io::Result<()> {
    write_private_file(path, bytes, prefix, true)
}

/// Writes a complete private file without replacing an existing destination.
pub(super) fn create_private_atomic(path: &Path, bytes: &[u8], prefix: &str) -> io::Result<()> {
    write_private_file(path, bytes, prefix, false)
}

fn write_private_file(path: &Path, bytes: &[u8], prefix: &str, replace: bool) -> io::Result<()> {
    let id = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_file_name(format!(
        ".{prefix}-{}-{timestamp}-{id}.tmp",
        std::process::id()
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if replace {
            fs::rename(&temp, path)?;
        } else {
            fs::hard_link(&temp, path)?;
            let _ = fs::remove_file(&temp);
        }
        if let Some(parent) = path.parent()
            && let Ok(directory) = File::open(parent)
        {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
pub(super) fn load_session(path: &Path) -> io::Result<Option<Session>> {
    Ok(load_sessions(path)?.and_then(|sessions| sessions.into_iter().next()))
}

#[cfg(test)]
pub(super) fn write_session_atomic(path: &Path, session: &Session) -> io::Result<()> {
    write_sessions_atomic(path, std::slice::from_ref(session), true)
}
