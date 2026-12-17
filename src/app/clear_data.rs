// SPDX-License-Identifier: GPL-3.0-only

//! Clearing browsing history and engine-held site data, cache and download records.

use std::collections::BTreeSet;
use std::sync::{Arc, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use elaris::engine_api::BrowsingData;
use elaris_core::context::{ContainerId, ContextKey, ProfileId};
use elaris_core::profiles::ProfileLease;
use elaris_core::settings::{BrowsingDataKind, SettingsChange};
use elaris_ui::Tx;

use crate::engine::{Engine, SessionScope};
use crate::storage::{HistoryMutation, Storage};

static QUIT_CLEANUP: Once = Once::new();
static QUIT_CLEANUP_NOTICE: Once = Once::new();

fn clear_once(
    on_quit: &Once,
    selected: &BTreeSet<BrowsingDataKind>,
    unread: bool,
    clear: impl FnOnce(),
) {
    if unread || !selected.is_empty() {
        on_quit.call_once(clear);
    }
}

/// How far back Clear Browsing Data reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ClearRange {
    LastHour,
    LastDay,
    LastWeek,
    #[default]
    AllTime,
}

impl ClearRange {
    pub(crate) const ALL: [Self; 4] =
        [Self::LastHour, Self::LastDay, Self::LastWeek, Self::AllTime];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::LastHour => "1 hour",
            Self::LastDay => "24 hours",
            Self::LastWeek => "7 days",
            Self::AllTime => "All time",
        }
    }

    /// The earliest time to clear from, or `None` for everything.
    fn since(self, now: SystemTime) -> Option<SystemTime> {
        const HOUR: u64 = 60 * 60;
        let seconds = match self {
            Self::LastHour => HOUR,
            Self::LastDay => 24 * HOUR,
            Self::LastWeek => 7 * 24 * HOUR,
            Self::AllTime => return None,
        };
        now.checked_sub(Duration::from_secs(seconds))
    }
}

/// The open Clear Browsing Data dialog and what it will remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClearDataDialog {
    pub(crate) range: ClearRange,
    pub(crate) history: bool,
    pub(crate) engine: BrowsingData,
}

impl Default for ClearDataDialog {
    fn default() -> Self {
        Self {
            range: ClearRange::default(),
            history: true,
            engine: BrowsingData {
                cache: true,
                site_data: true,
                download_history: false,
            },
        }
    }
}

impl ClearDataDialog {
    pub(crate) fn has_selection(&self) -> bool {
        BrowsingDataKind::ALL
            .into_iter()
            .any(|kind| self.selected(kind))
    }

    pub(crate) fn selected(&self, kind: BrowsingDataKind) -> bool {
        match kind {
            BrowsingDataKind::History => self.history,
            BrowsingDataKind::SiteData => self.engine.site_data,
            BrowsingDataKind::Cache => self.engine.cache,
            BrowsingDataKind::DownloadHistory => self.engine.download_history,
        }
    }

    pub(crate) fn toggle(&mut self, kind: BrowsingDataKind) {
        let value = match kind {
            BrowsingDataKind::History => &mut self.history,
            BrowsingDataKind::SiteData => &mut self.engine.site_data,
            BrowsingDataKind::Cache => &mut self.engine.cache,
            BrowsingDataKind::DownloadHistory => &mut self.engine.download_history,
        };
        *value = !*value;
    }
}

impl super::AppState {
    pub(super) fn clear_saved_history(&self, profile: ProfileId) -> Result<(), String> {
        let storage = self
            .session_storage()
            .ok_or("Session storage unavailable")?;
        let shared = self.session_shared();
        let mut windows = shared.sessions();
        shared
            .history_cleared
            .write()
            .expect("history cutoff lock poisoned")
            .insert(profile.raw(), std::time::Instant::now());
        windows.forget_profile(profile.raw());
        storage.commit_merged_session(windows.snapshot())
    }

    pub(crate) fn toggle_clear_on_quit(&mut self, kind: BrowsingDataKind) {
        self.sync_shared_settings();
        if !self.settings.clear_on_quit.remove(&kind) {
            self.settings.clear_on_quit.insert(kind);
        }
        self.save_setting(SettingsChange::ClearOnQuit(
            self.settings.clear_on_quit.clone(),
        ));
    }

    pub(crate) fn previous_quit_cleanup_incomplete(&self) -> bool {
        self.storage
            .as_ref()
            .is_some_and(|storage| storage.previous_quit_cleanup_incomplete())
    }

    pub(super) fn report_incomplete_quit_cleanup(&mut self, tx: &mut Tx) {
        if self.previous_quit_cleanup_incomplete() {
            QUIT_CLEANUP_NOTICE.call_once(|| {
                self.toasts
                    .show(tx, "The last browsing data cleanup may not have finished.");
            });
        }
    }

    /// Clears what each profile's own settings ask for when the browser quits, in its own
    /// storage and its own engine session.
    pub(super) fn clear_browsing_data_on_quit(&mut self) {
        self.sync_shared_settings();
        let (profiles, unread) = self.quit_cleanup_profiles();
        let selected: BTreeSet<_> = profiles
            .iter()
            .flat_map(|profile| profile.selected.iter().copied())
            .collect();
        clear_once(&QUIT_CLEANUP, &selected, !unread.is_empty(), || {
            let session_storage = self.session_storage();
            let storage = session_storage.as_deref();
            if let Some(storage) = storage
                && let Err(error) = storage.mark_quit_cleanup_pending()
            {
                elaris_core::log::warn!("storage", "could not mark quit cleanup pending: {error}");
            }

            let engine_data: Vec<_> = profiles
                .iter()
                .filter_map(QuitCleanup::engine_data)
                .collect();
            let mut failures = unread;
            if !engine_data.is_empty()
                && let Err(error) = Engine::clear_on_quit(engine_data)
            {
                failures.push(error);
            }
            failures.extend(clear_profiles_on_quit(&profiles));
            for profile in &profiles {
                if profile.selected.contains(&BrowsingDataKind::History)
                    && let Err(error) = self.clear_saved_history(profile.profile)
                {
                    failures.push(format!(
                        "profile {} saved tabs: {error}",
                        profile.profile.raw()
                    ));
                }
            }

            if failures.is_empty() {
                if let Some(storage) = storage
                    && let Err(error) = storage.mark_quit_cleanup_complete()
                {
                    elaris_core::log::warn!(
                        "storage",
                        "could not mark quit cleanup complete: {error}"
                    );
                }
            } else {
                elaris_core::log::warn!(
                    "storage",
                    "browsing data cleanup on quit was incomplete: {}",
                    failures.join("; ")
                );
            }
        });
    }

    pub(crate) fn open_clear_data(&mut self) {
        self.clear_data = Some(ClearDataDialog::default());
        self.clear_data_status = None;
    }

    pub(crate) fn update_clear_data(&mut self, update: impl FnOnce(&mut ClearDataDialog)) {
        if let Some(dialog) = &mut self.clear_data {
            update(dialog);
        }
    }

    /// Clears what the dialog selected and closes it.
    pub(crate) fn confirm_clear_data(&mut self, tx: &mut Tx) {
        let Some(dialog) = self.clear_data.take() else {
            return;
        };
        if !dialog.has_selection() {
            return;
        }
        let since = dialog.range.since(SystemTime::now());
        if dialog.engine.download_history
            && let Some(storage) = &self.storage
        {
            storage.clear_startup_download_history(since);
        }
        let failed = if dialog.history {
            let mutation = since.map_or(HistoryMutation::Clear, |since| {
                HistoryMutation::ClearSince(unix_micros(since))
            });
            let queued = (since.is_some()
                || self.clear_saved_history(self.window_profile()).is_ok())
                && self.storage.as_ref().is_some_and(|storage| {
                    storage.history().mutate(self.window_id, mutation).is_ok()
                });
            self.clear_data_pending = queued;
            !queued
        } else {
            false
        };
        self.browser.clear_browsing_data(since, dialog.engine);
        self.clear_data_status = failed.then(|| "Could not clear browsing history.".into());
        if !dialog.history {
            self.toasts.show(tx, "Browsing data cleared");
        }
    }
}

/// One profile's cleanup at quit: what its settings ask for, its storage and its lease.
pub(super) struct QuitCleanup {
    pub(super) profile: ProfileId,
    pub(super) selected: BTreeSet<BrowsingDataKind>,
    pub(super) storage: Arc<Storage>,
    pub(super) lease: Option<Arc<ProfileLease>>,
}

impl QuitCleanup {
    /// The engine data this profile clears, in the engine's own session for the default profile
    /// and in its native session for any other. None when it clears nothing there.
    fn engine_data(&self) -> Option<(Option<SessionScope>, BrowsingData)> {
        let data = BrowsingData {
            cache: self.selected.contains(&BrowsingDataKind::Cache),
            site_data: self.selected.contains(&BrowsingDataKind::SiteData),
            download_history: self.selected.contains(&BrowsingDataKind::DownloadHistory),
        };
        if data == BrowsingData::default() {
            return None;
        }
        if self.profile == ProfileId::DEFAULT {
            return Some((None, data));
        }
        let scope = SessionScope {
            key: ContextKey::Persistent(self.profile, ContainerId::DEFAULT),
            lease: Arc::clone(self.lease.as_ref()?),
        };
        Some((Some(scope), data))
    }
}

/// Clears each profile's saved history and download records that its own settings ask for.
/// The errors, one per profile that failed.
fn clear_profiles_on_quit(profiles: &[QuitCleanup]) -> Vec<String> {
    profiles
        .iter()
        .filter_map(|profile| {
            let history = profile.selected.contains(&BrowsingDataKind::History);
            let downloads = profile
                .selected
                .contains(&BrowsingDataKind::DownloadHistory);
            (history || downloads)
                .then(|| profile.storage.clear_on_quit(history, downloads).err())
                .flatten()
        })
        .collect()
}

fn unix_micros(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
        .min(i64::MAX as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quitting_clears_each_profiles_history_only_when_its_own_settings_ask() {
        use elaris_core::history::History;
        use elaris_core::paths::{Paths, Platform};
        let open = |dir: &tempfile::TempDir| {
            let paths = Paths::resolve_with(
                Platform::MacOs,
                Some(dir.path()),
                None,
                None,
                None,
                None,
                false,
            )
            .unwrap();
            History::open(&paths.history_file)
                .unwrap()
                .record_visit("https://example.test/", "Example")
                .unwrap();
            (Arc::new(Storage::open(paths.clone()).unwrap()), paths)
        };
        let (personal, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ((personal, personal_paths), (work, work_paths)) = (open(&personal), open(&work));
        let cleanup = |selected, storage| QuitCleanup {
            profile: ProfileId::DEFAULT,
            selected,
            storage,
            lease: None,
        };
        let failures = clear_profiles_on_quit(&[
            cleanup(BTreeSet::new(), personal),
            cleanup(BTreeSet::from([BrowsingDataKind::History]), work),
        ]);
        assert!(failures.is_empty(), "{failures:?}");
        let visits = |paths: &Paths| {
            History::open(&paths.history_file)
                .unwrap()
                .search("Example", 10)
                .unwrap()
                .len()
        };
        assert_eq!(visits(&personal_paths), 1, "Personal did not ask");
        assert_eq!(visits(&work_paths), 0, "Work asked");
    }

    #[test]
    fn each_profile_clears_engine_data_in_its_own_session() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = crate::profiles::Profiles::open(
            elaris_core::paths::Paths::for_profile_root(dir.path()),
        )
        .unwrap();
        let work = profiles.registry().create("Work").unwrap();
        let services = profiles.services(work).unwrap();
        let cleanup = |profile, selected: &[BrowsingDataKind]| QuitCleanup {
            profile,
            selected: selected.iter().copied().collect(),
            storage: Arc::clone(services.storage()),
            lease: Some(services.lease()),
        };
        assert!(
            cleanup(ProfileId::DEFAULT, &[BrowsingDataKind::History])
                .engine_data()
                .is_none()
        );
        let (scope, data) = cleanup(work, &[BrowsingDataKind::SiteData])
            .engine_data()
            .unwrap();
        assert_eq!(
            scope.unwrap().key,
            ContextKey::Persistent(work, ContainerId::DEFAULT)
        );
        assert!(data.site_data && !data.cache);
        let (scope, data) = cleanup(ProfileId::DEFAULT, &[BrowsingDataKind::Cache])
            .engine_data()
            .unwrap();
        assert!(scope.is_none() && data.cache && !data.site_data);
    }

    #[test]
    fn window_quit_hooks_clear_once_and_only_when_opted_in() {
        let on_quit = Once::new();
        let mut passes = 0;
        clear_once(&on_quit, &BTreeSet::new(), false, || passes += 1);
        assert_eq!(passes, 0);
        let selected = BTreeSet::from([BrowsingDataKind::History]);
        for _ in 0..3 {
            clear_once(&on_quit, &selected, false, || passes += 1);
        }
        assert_eq!(passes, 1);
        let unread = Once::new();
        clear_once(&unread, &BTreeSet::new(), true, || passes += 1);
        assert_eq!(
            passes, 2,
            "a profile whose choices are unknown still runs and marks cleanup"
        );
    }

    #[test]
    fn ranges_reach_back_from_now_and_all_time_has_no_start() {
        let now = UNIX_EPOCH + Duration::from_secs(30 * 24 * 60 * 60);
        assert_eq!(
            ClearRange::LastHour.since(now),
            Some(now - Duration::from_secs(3600))
        );
        assert_eq!(
            ClearRange::LastWeek.since(now),
            Some(now - Duration::from_secs(7 * 24 * 3600))
        );
        assert_eq!(ClearRange::AllTime.since(now), None);
    }

    #[test]
    fn the_dialog_needs_something_selected() {
        let mut dialog = ClearDataDialog::default();
        assert!(dialog.has_selection());
        dialog.history = false;
        dialog.engine = BrowsingData::default();
        assert!(!dialog.has_selection());
    }
}
