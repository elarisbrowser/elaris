// SPDX-License-Identifier: GPL-3.0-only

//! Download state and requests, independent of Rune and Ladybird's C++ types.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DOWNLOAD_ID: AtomicU64 = AtomicU64::new(1);

/// A browser-assigned identifier that stays stable for the lifetime of a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DownloadId(u64);

impl DownloadId {
    /// The numeric value, useful for logs and persistence.
    pub fn get(self) -> u64 {
        self.0
    }

    /// Reserves a process-unique identifier for a new download.
    ///
    /// # Errors
    /// Returns [`Error::IdExhausted`] when the counter cannot advance without wrapping.
    pub fn next() -> Result<Self, Error> {
        let mut id = NEXT_DOWNLOAD_ID.load(Ordering::Relaxed);
        loop {
            let next = id.checked_add(1).ok_or(Error::IdExhausted)?;
            match NEXT_DOWNLOAD_ID.compare_exchange_weak(
                id,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(Self(id)),
                Err(actual) => id = actual,
            }
        }
    }
}

/// A request to save a URL using Ladybird's browser networking stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The HTTP or HTTPS URL to fetch.
    pub url: String,
    /// An optional name supplied by the caller; Ladybird sanitizes it before saving.
    pub suggested_filename: Option<String>,
    /// An exact file to write, chosen by the user. Replaces any file already there.
    pub destination: Option<PathBuf>,
}

impl Request {
    /// Creates a request with no caller supplied filename.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            suggested_filename: None,
            destination: None,
        }
    }

    /// Sets the filename Ladybird uses if the response does not suggest one.
    pub fn suggested_filename(mut self, filename: impl Into<String>) -> Self {
        self.suggested_filename = Some(filename.into());
        self
    }

    /// Writes to this exact path instead of the Downloads directory.
    pub fn destination(mut self, path: PathBuf) -> Self {
        self.destination = Some(path);
        self
    }
}

/// The lifecycle of a download shown by Elaris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// Elaris queued the request and Ladybird has not confirmed it yet.
    Pending,
    /// Ladybird is receiving and writing response data.
    Downloading,
    /// Stopped part way by the user or a previous shutdown; it can resume.
    Paused,
    /// The completed file is available at [`Download::destination`].
    Completed,
    /// Ladybird could not finish or save the file.
    Failed,
    /// The user or browser stopped the transfer.
    Cancelled,
}

/// A download's current, UI-independent state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// The stable browser identifier.
    pub id: DownloadId,
    /// The suggested filename, after Ladybird has sanitized it when available.
    pub filename: String,
    /// The original URL that initiated the download.
    pub source_url: String,
    /// The final destination, once Ladybird has selected one.
    pub destination: Option<PathBuf>,
    /// The current lifecycle state.
    pub status: Status,
    /// Bytes written so far.
    pub bytes_downloaded: u64,
    /// Response length, when the server supplied it.
    pub total_bytes: Option<u64>,
    /// A transfer, file-system, open, or reveal error, if one has occurred.
    pub error: Option<String>,
    /// When this browser first learned of the download, for time-ranged clearing.
    pub started_at: std::time::SystemTime,
    /// Started from a private window, so only private windows list it.
    pub private: bool,
    /// Restored from a previous run and not yet resumed in this one.
    pub from_previous_session: bool,
    /// The server supports ranges, so a pause or restart can continue where it stopped.
    pub can_resume: bool,
    /// Ladybird lost the connection and will try again by itself.
    pub retrying: bool,
}

impl Status {
    /// Still transferring or able to continue: not yet part of the download history.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Downloading | Self::Paused)
    }
}

impl Download {
    /// Creates the initial state before Ladybird confirms a queued request.
    pub fn pending(id: DownloadId, request: &Request, url: String) -> Self {
        let filename = request
            .destination
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .or_else(|| request.suggested_filename.clone())
            .or_else(|| url.rsplit('/').next().map(str::to_owned))
            .filter(|filename| !filename.is_empty())
            .unwrap_or_else(|| "download".to_owned());
        Self {
            id,
            filename,
            source_url: url,
            destination: None,
            status: Status::Pending,
            bytes_downloaded: 0,
            total_bytes: None,
            error: None,
            started_at: std::time::SystemTime::now(),
            private: false,
            from_previous_session: false,
            can_resume: false,
            retrying: false,
        }
    }
}

impl Download {
    /// A file the browser saved itself, such as a screenshot, already complete at `path`; or, without
    /// a path, one it could not save, and why.
    pub fn saved(
        id: DownloadId,
        source_url: String,
        path: Result<PathBuf, String>,
        private: bool,
    ) -> Self {
        let (filename, destination, status, error, bytes) = match path {
            Ok(path) => (
                path.file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                Some(path.clone()),
                Status::Completed,
                None,
                std::fs::metadata(&path).map_or(0, |metadata| metadata.len()),
            ),
            Err(error) => (
                "Screenshot".to_owned(),
                None,
                Status::Failed,
                Some(error),
                0,
            ),
        };
        Self {
            id,
            filename,
            source_url,
            destination,
            status,
            bytes_downloaded: bytes,
            total_bytes: Some(bytes),
            error,
            started_at: std::time::SystemTime::now(),
            private,
            from_previous_session: false,
            can_resume: false,
            retrying: false,
        }
    }
}

/// The status an app-wide download indicator may show outside the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PublicProgress {
    /// Pending and running non-private transfers, excluding paused entries.
    pub count: usize,
    /// Byte-weighted completion (0–100), when every active transfer has a known length.
    pub percent: Option<u8>,
}

impl PublicProgress {
    /// Summarizes active downloads without exposing activity from private windows.
    pub fn from_downloads<'a>(downloads: impl IntoIterator<Item = &'a Download>) -> Self {
        let mut count = 0;
        let mut received = 0_u128;
        let mut total = 0_u128;
        let mut known = true;
        for download in downloads {
            if download.private || !matches!(download.status, Status::Pending | Status::Downloading)
            {
                continue;
            }
            count += 1;
            if let Some(length) = download.total_bytes.filter(|length| *length > 0) {
                received += u128::from(download.bytes_downloaded.min(length));
                total += u128::from(length);
            } else {
                known = false;
            }
        }
        let percent = if known && total > 0 {
            Some((received * 100 / total) as u8)
        } else {
            None
        };
        Self { count, percent }
    }
}

/// A Ladybird snapshot copied across the bridge and assigned a browser identifier by Rust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// The current suggested or final filename.
    pub filename: String,
    /// The original URL that initiated the download.
    pub source_url: String,
    /// The selected destination, when it can be represented as a native path.
    pub destination: Option<PathBuf>,
    /// The lifecycle state.
    pub status: Status,
    /// Bytes written so far.
    pub bytes_downloaded: u64,
    /// Response length, when known.
    pub total_bytes: Option<u64>,
    /// The transfer error, when Ladybird reports one.
    pub error: Option<String>,
    /// Started from a private window.
    pub private: bool,
    /// The server supports ranges.
    pub can_resume: bool,
    /// Waiting to retry a lost connection.
    pub retrying: bool,
    /// The engine's first report of this transfer.
    pub announced: bool,
    pub native_id: u64,
}

impl Update {
    /// The Ladybird-side identifier used internally to cancel this transfer.
    pub fn native_id(&self) -> u64 {
        self.native_id
    }

    /// Applies this snapshot to the stable browser identifier assigned by Rust.
    pub fn into_download(self, id: DownloadId) -> Download {
        Download {
            id,
            filename: self.filename,
            source_url: self.source_url,
            destination: self.destination,
            status: self.status,
            bytes_downloaded: self.bytes_downloaded,
            total_bytes: self.total_bytes,
            error: self.error,
            started_at: std::time::SystemTime::now(),
            private: self.private,
            from_previous_session: false,
            can_resume: self.can_resume,
            retrying: self.retrying,
        }
    }
}

/// An invalid request or an operation that cannot be applied to the current download state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The request is not an HTTP or HTTPS URL.
    InvalidAddress,
    /// The engine is not connected.
    EngineUnavailable,
    /// No download has this identifier.
    NoSuchDownload,
    /// The requested action does not match the download's state.
    InvalidState,
    /// The browser exhausted its 64-bit download identifier space.
    IdExhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "download URL must use HTTP or HTTPS",
            Self::EngineUnavailable => "the web engine is unavailable",
            Self::NoSuchDownload => "no download has that identifier",
            Self::InvalidState => "the download is not in a state that allows this action",
            Self::IdExhausted => "download identifiers are exhausted",
        })
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod progress_tests {
    use super::*;

    fn download(length: Option<u64>, bytes: u64) -> Download {
        let request = Request::new("https://example.com/file");
        let mut download =
            Download::pending(DownloadId::next().unwrap(), &request, request.url.clone());
        download.status = Status::Downloading;
        download.total_bytes = length;
        download.bytes_downloaded = bytes;
        download
    }

    #[test]
    fn progress_is_weighted_by_bytes_across_downloads() {
        let downloads = [download(Some(100), 50), download(Some(900), 750)];
        assert_eq!(
            PublicProgress::from_downloads(&downloads),
            PublicProgress {
                count: 2,
                percent: Some(80)
            }
        );
    }

    #[test]
    fn a_pending_or_unknown_size_transfer_keeps_the_count_without_a_percentage() {
        let finished_part = download(Some(100), 75);
        let mut unknown = download(None, 0);
        unknown.status = Status::Pending;
        assert_eq!(
            PublicProgress::from_downloads([&finished_part, &unknown]),
            PublicProgress {
                count: 2,
                percent: None
            }
        );
        unknown.total_bytes = Some(0);
        assert_eq!(PublicProgress::from_downloads([&unknown]).percent, None);
    }

    #[test]
    fn only_public_transfers_that_are_running_or_pending_are_shown() {
        let mut private = download(Some(100), 90);
        private.private = true;
        let mut inactive = [
            Status::Paused,
            Status::Completed,
            Status::Failed,
            Status::Cancelled,
        ]
        .map(|status| {
            let mut download = download(Some(100), 100);
            download.status = status;
            download
        });
        let ignored = inactive.iter().chain([&private]);
        assert_eq!(
            PublicProgress::from_downloads(ignored.clone()),
            PublicProgress::default()
        );
        let active = download(Some(100), 10);
        assert_eq!(
            PublicProgress::from_downloads(ignored.chain([&active])),
            PublicProgress {
                count: 1,
                percent: Some(10)
            }
        );
        inactive[0].status = Status::Downloading;
        assert_eq!(PublicProgress::from_downloads(&inactive).count, 1);
    }

    #[test]
    fn inconsistent_byte_counts_are_clamped_and_large_totals_do_not_overflow() {
        let downloads = [
            download(Some(1), u64::MAX),
            download(Some(u64::MAX), u64::MAX),
        ];
        assert_eq!(
            PublicProgress::from_downloads(&downloads).percent,
            Some(100)
        );
    }
}
