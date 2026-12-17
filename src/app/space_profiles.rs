// SPDX-License-Identifier: GPL-3.0-only

//! Which profile each part of a window browses with. Every tab lives in its own profile for its
//! whole life, and every space names the profile its new tabs open in, so a space can hold tabs
//! of several. The window's profile-level state (settings, permissions, history, bookmarks,
//! Passport) follows the profile of the space on screen. The window's saved
//! session belongs to the application, so it is kept in the default profile's session file.

use std::borrow::Cow;
use std::sync::Arc;

use elaris_core::context::ProfileId;
#[cfg(feature = "ladybird-bridge")]
use elaris_core::permissions::PermissionKind;
use elaris_core::permissions::PermissionStore;
use elaris_core::settings::{Settings, SettingsChange};
use elaris_session::Session;

use super::AppState;
#[cfg(feature = "ladybird-bridge")]
use crate::engine::{Command, Engine};
use crate::profiles::{ProfileServices, ProfileShared};
use crate::storage::Storage;
use crate::tab::Tab;

impl AppState {
    /// Opens the New Tab button's list of profiles where `point` was pressed.
    pub(crate) fn open_new_tab_menu(&mut self, point: elaris_ui::PointerPress) {
        self.open_context_menu(None, point);
        self.context_new_tab = true;
    }

    /// Whether the open sidebar menu is the New Tab button's list of profiles.
    pub(crate) fn new_tab_menu_open(&self) -> bool {
        self.context_menu.is_some() && self.context_new_tab
    }

    /// Whether the New Tab button offers a choice of profile: a window with spaces and more than
    /// one profile that can open.
    pub(crate) fn offers_new_tab_profiles(&self) -> bool {
        self.has_spaces()
            && self
                .profile_list()
                .iter()
                .filter(|profile| profile.state == elaris_core::profiles::ProfileState::Active)
                .count()
                > 1
    }

    /// Opens a New Tab browsing with `profile`, in the space on screen, or with
    /// `profile_tabs_in_own_space` in the space of `profile` last on screen when there is one.
    pub(crate) fn new_tab_in_profile(&mut self, profile: ProfileId, tx: &mut elaris_ui::Tx) {
        let Some(profile) = self.represent_profile(profile.raw()) else {
            self.address_error = Some("This profile cannot be opened.".into());
            return;
        };
        if self.app_setting(|settings| settings.profile_tabs_in_own_space)
            && let Some(space) = self.browser.last_space_of(profile)
            && space != self.browser.active_space()
        {
            self.switch_space(space, tx);
        }
        super::lifecycle::new_tab_as(self, Some(profile), tx);
    }

    /// The default profile's services, which hold every window's saved session. None before
    /// profiles open, as in tests, where the window's own storage stands in.
    fn home(&self) -> Option<Arc<ProfileServices>> {
        crate::profiles::opened()?
            .services(ProfileId::DEFAULT)
            .inspect_err(|error| {
                elaris_core::log::error!("storage", "cannot open the default profile: {error}");
            })
            .ok()
    }

    /// Where this window's session is saved.
    pub(super) fn session_storage(&self) -> Option<Arc<Storage>> {
        match self.home() {
            Some(home) => Some(Arc::clone(home.storage())),
            None => self.storage.clone(),
        }
    }

    /// The map of open windows whose sessions share [`Self::session_storage`].
    pub(super) fn session_shared(&self) -> Arc<ProfileShared> {
        self.home().map_or_else(
            || Arc::clone(&self.shared),
            |home| Arc::clone(home.shared()),
        )
    }

    /// Lets this window's spaces use the window's own profile, before any page opens.
    pub(super) fn adopt_window_profile(&mut self) {
        let Some(services) = self._profile.clone() else {
            return;
        };
        self.browser
            .start_in_profile(services.id(), Some(services.lease()));
        self.browser
            .share_profile_downloads(services.id(), services.shared().downloads());
        self.represented.insert(services.id(), services);
    }

    /// Opens the profile sessions store as `raw` for this window's spaces, and hands a running
    /// engine its settings. None for a profile that is deleted, unknown or cannot open, and in a
    /// private window, which browses only in its own session.
    pub(super) fn represent_profile(&mut self, raw: u64) -> Option<ProfileId> {
        if let Some(profile) = self.browser.profile_by_raw(raw) {
            return Some(profile);
        }
        if self.browser.private {
            return None;
        }
        let host = crate::profiles::opened()?;
        let id = host
            .list()
            .ok()?
            .into_iter()
            .find(|profile| profile.id.raw() == raw)?
            .id;
        let services = host
            .services(id)
            .inspect_err(|error| {
                elaris_core::log::warn!("storage", "cannot open profile {raw}: {error}");
            })
            .ok()?;
        #[cfg_attr(not(feature = "ladybird-bridge"), allow(unused_variables))]
        let (settings, permissions) = preferences(&services);
        #[cfg_attr(not(feature = "ladybird-bridge"), allow(unused_variables))]
        if let Some(engine) = self.browser.add_profile(id, Some(services.lease())) {
            #[cfg(feature = "ladybird-bridge")]
            send_preferences(&engine, &settings, &permissions);
        }
        self.browser
            .set_zoom_preferences(id, settings.page_zoom, &settings.site_zoom);
        self.browser
            .share_profile_downloads(id, services.shared().downloads());
        self.represented.insert(id, services);
        Some(id)
    }

    /// Lets go of the profiles this window no longer uses, so their sessions can close. A profile
    /// whose download history waits for its launch data stays until that write is queued, and a
    /// window waits while a move from or to it is pending.
    pub(super) fn retire_unused_profiles(&mut self) {
        if super::transfer::involves(self.window_id) {
            return;
        }
        let window = self.window_profile();
        let represented = &self.represented;
        let keep = |profile: ProfileId| {
            profile == window
                || represented
                    .get(&profile)
                    .is_some_and(|services| services.shared().download_history_write_pending())
        };
        for profile in self.browser.retire_unused_profiles(keep) {
            self.represented.remove(&profile);
        }
    }

    /// Gives the engine session of every profile this window browses with its settings, through
    /// `engine`, the window's own handle.
    #[cfg(feature = "ladybird-bridge")]
    pub(super) fn send_all_preferences(&self, engine: &Engine) {
        let engine = engine.in_mode(self.browser.private);
        if self.browser.private {
            send_preferences(&engine, &self.settings, &self.permission_store);
            return;
        }
        let window_profile = self.window_profile();
        for profile in self.browser.profiles() {
            if profile == window_profile {
                send_preferences(&engine, &self.settings, &self.permission_store);
            } else if let Some(services) = self.represented.get(&profile) {
                let (settings, permissions) = preferences(services);
                let handle = engine.for_profile(profile, Some(services.lease()));
                send_preferences(&handle, &settings, &permissions);
            }
        }
    }

    /// The storage of `profile`, which holds the history of the pages that browse with it.
    pub(super) fn profile_storage(&self, profile: ProfileId) -> Option<&Arc<Storage>> {
        match self.represented.get(&profile) {
            Some(services) => Some(services.storage()),
            None if profile == self.window_profile() => self.storage.as_ref(),
            None => None,
        }
    }

    /// Saves `profile`'s download history once its list changed.
    pub(super) fn persist_download_history(&self, profile: ProfileId) {
        let (Some(storage), shared) = (
            self.profile_storage(profile),
            self.represented
                .get(&profile)
                .map_or(&self.shared, |services| services.shared()),
        ) else {
            return;
        };
        shared.persist_download_history(storage, || {
            self.browser.encoded_download_history_of(profile)
        });
    }

    /// The settings `profile` browses with, read without opening the profile for this window.
    pub(super) fn profile_settings(&self, profile: ProfileId) -> Settings {
        if profile == self.window_profile() {
            return self.settings.clone();
        }
        let services = self
            .represented
            .get(&profile)
            .cloned()
            .or_else(|| crate::profiles::opened()?.services(profile).ok());
        services.map_or_else(Settings::default, |services| preferences(&services).0)
    }

    /// What each profile used this run clears when the browser quits, by its own settings, and
    /// which profiles could not say: one that would not open, or whose settings failed to load.
    pub(super) fn quit_cleanup_profiles(
        &self,
    ) -> (Vec<super::clear_data::QuitCleanup>, Vec<String>) {
        use super::clear_data::QuitCleanup;
        let Some(host) = crate::profiles::opened() else {
            let cleanups = self
                .storage
                .iter()
                .map(|storage| QuitCleanup {
                    profile: self.window_profile(),
                    selected: self.settings.clear_on_quit.clone(),
                    storage: Arc::clone(storage),
                    lease: None,
                })
                .collect();
            return (cleanups, Vec::new());
        };
        let (used, mut failures) = host.used();
        let cleanups = used
            .into_iter()
            .map(|services| {
                if let Some(Err(error)) = services.storage().take_config_load() {
                    failures.push(format!("profile {} settings: {error}", services.id().raw()));
                }
                QuitCleanup {
                    profile: services.id(),
                    selected: if services.id() == self.window_profile() {
                        self.settings.clear_on_quit.clone()
                    } else {
                        preferences(&services).0.clear_on_quit
                    },
                    storage: Arc::clone(services.storage()),
                    lease: Some(services.lease()),
                }
            })
            .collect();
        (cleanups, failures)
    }

    /// A setting that holds for the whole app, read from the default profile's settings whichever
    /// profile is on screen. Before profiles open, as in tests, the window's own settings stand in.
    pub(crate) fn app_setting<T>(&self, read: impl FnOnce(&Settings) -> T) -> T {
        if self.window_profile() == ProfileId::DEFAULT {
            return read(&self.settings);
        }
        match self.home() {
            Some(home) => read(&preferences(&home).0),
            None => read(&Settings::default()),
        }
    }

    /// Saves an app-wide setting to the default profile, whichever profile is on screen.
    pub(super) fn save_app_setting(
        &mut self,
        change: SettingsChange,
        write: impl FnOnce(&mut Settings),
    ) {
        if self.window_profile() == ProfileId::DEFAULT {
            write(&mut self.settings);
            self.save_setting(change);
            return;
        }
        let Some(home) = self.home() else {
            return;
        };
        let (mut settings, _) = preferences(&home);
        write(&mut settings);
        home.shared().publish_settings(&settings);
        if let Err(error) = home.storage().save_setting(change) {
            self.configuration_issue = Some(error);
        }
    }

    /// The custom filter rules. The engine applies them to every page whatever its profile, so
    /// they are the default profile's alone.
    pub(crate) fn custom_filters(&self) -> String {
        self.app_setting(|settings| settings.content_blocking.custom_filters.clone())
    }

    /// Saves the custom filter rules to the default profile, whichever profile is on screen.
    pub(super) fn save_custom_filters(&mut self, filters: String) {
        let change = SettingsChange::ContentBlockingCustomFilters(filters.clone());
        self.save_app_setting(change, |settings| {
            settings.content_blocking.custom_filters = filters;
        });
    }

    /// Hands the engine the custom filter rules, which hold for every profile.
    pub(super) fn sync_custom_filters(&self) {
        self.browser
            .send_application(crate::engine::Command::SetCustomContentBlockerFilters(
                self.custom_filters(),
                self.engine_owner().key(),
            ));
    }

    /// Saves a site zoom changed on a page of `profile`, a profile not on screen.
    pub(super) fn save_profile_site_zoom(
        &mut self,
        profile: ProfileId,
        origin: String,
        zoom: Option<u16>,
    ) {
        let Some(services) = self.represented.get(&profile).cloned() else {
            return;
        };
        let (mut settings, _) = preferences(&services);
        match zoom {
            Some(zoom) => settings.site_zoom.insert(origin.clone(), zoom),
            None => settings.site_zoom.remove(&origin),
        };
        services.shared().publish_settings(&settings);
        if let Err(error) = services
            .storage()
            .save_setting(SettingsChange::SiteZoom(origin, zoom))
        {
            self.configuration_issue = Some(error);
        }
    }

    /// Keeps a choice a page of `profile`, a profile not on screen, asked to keep, unless the
    /// site already has one.
    pub(super) fn keep_profile_permission(
        &mut self,
        profile: ProfileId,
        origin: String,
        kind: elaris_core::permissions::PermissionKind,
        permission: elaris_core::permissions::PermissionState,
    ) {
        let Some(services) = self.represented.get(&profile).cloned() else {
            return;
        };
        let (_, mut permissions) = preferences(&services);
        if permissions.state(&origin, kind) != elaris_core::permissions::PermissionState::Ask {
            return;
        }
        permissions.set(&origin, kind, permission);
        services.shared().publish_permissions(&permissions);
        if let Err(error) = services.storage().save_permission(origin, kind, permission) {
            self.configuration_issue = Some(error);
        }
    }

    /// The services of the active page's profile when it is not the window's, `Ok(None)` when it
    /// is. An error when that profile is not open here, so its choices are never made elsewhere.
    fn page_owner(&self) -> Result<Option<Arc<ProfileServices>>, ()> {
        let Some(owner) = self.browser.active_tab().map(Tab::profile) else {
            return Ok(None);
        };
        if self.browser.private || owner == self.window_profile() {
            return Ok(None);
        }
        self.represented.get(&owner).cloned().map(Some).ok_or(())
    }

    /// The settings and site choices of the active page's profile, which the site controls show.
    pub(crate) fn site_preferences(&self) -> (Cow<'_, Settings>, Cow<'_, PermissionStore>) {
        match self.page_owner() {
            Ok(None) => (
                Cow::Borrowed(&self.settings),
                Cow::Borrowed(&self.permission_store),
            ),
            Ok(Some(services)) => {
                let (settings, permissions) = preferences(&services);
                (Cow::Owned(settings), Cow::Owned(permissions))
            }
            Err(()) => (
                Cow::Owned(Settings::default()),
                Cow::Owned(PermissionStore::default()),
            ),
        }
    }

    /// Runs `change` with the active page's profile in place of the window's: its settings, site
    /// choices, storage and engine handle. None when that profile is not open here.
    pub(crate) fn as_page_owner<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let services = match self.page_owner() {
            Ok(None) => return Some(change(self)),
            Ok(Some(services)) => services,
            Err(()) => return None,
        };
        let (settings, permissions) = preferences(&services);
        let settings = std::mem::replace(&mut self.settings, settings);
        let permissions = std::mem::replace(&mut self.permission_store, permissions);
        let storage = self.storage.replace(Arc::clone(services.storage()));
        let shared = std::mem::replace(&mut self.shared, Arc::clone(services.shared()));
        let engine = self.browser.engine_as(services.id());
        let result = change(self);
        self.browser.restore_engine(engine);
        self.shared = shared;
        self.storage = storage;
        self.permission_store = permissions;
        self.settings = settings;
        Some(result)
    }

    /// Moves the window's profile-level state to the profile of the space on screen.
    pub(super) fn follow_space_profile(&mut self) {
        if self.browser.private {
            return;
        }
        let active = self.browser.active_profile();
        if active == self.window_profile() {
            return;
        }
        if let Some(services) = self.represented.get(&active).cloned() {
            self.bind_profile(services);
        }
    }

    fn bind_profile(&mut self, services: Arc<ProfileServices>) {
        // Fetches fill the bookmarks they were started for, which are about to change.
        self.release_bookmark_fetches();
        self.browser.cancel_fetches();
        let (settings, permissions) = preferences(&services);
        let shared = Arc::clone(services.shared());
        self.shared_settings_revision = shared.settings(Settings::default()).1;
        self.shared_permissions_revision = shared.permissions(PermissionStore::default()).1;
        self.storage = Some(Arc::clone(services.storage()));
        self.config_file = Some(services.paths().config_file.clone());
        self.shared = shared;
        self._profile = Some(services);
        self.permission_store = permissions;
        self.prepare_chrome(&settings);
        self.settings = settings;
        self.browser.set_zoom_preferences(
            self.window_profile(),
            self.settings.page_zoom,
            &self.settings.site_zoom,
        );
        self.browser
            .set_download_directory(self.engine_download_directory());
        let has_storage = self.storage.is_some();
        self.bookmarks =
            super::bookmarks::BookmarksState::with_list(self.shared.bookmarks(has_storage));
        self.passport =
            super::passport::PassportState::with_shared(self.shared.passport(has_storage));
        self.browser
            .share_downloads(self.window_profile(), self.shared.downloads());
        self.history_page = Default::default();
        self.history_revision = 0;
        self.browsing_data_size_bytes = None;
        self.suggestion_cache.take();
        self.bookmark_hint_cache.take();
        super::registry::note_window_profile(self.window_id, self.window_profile());
        #[cfg(feature = "ladybird-bridge")]
        if let Some(engine) = self.browser.engine() {
            send_preferences(engine, &self.settings, &self.permission_store);
        }
    }

    /// Deletes `profile` with `delete` unless a space, tab or favourite of any window uses it,
    /// then drops it from every saved window. The check, the deletion and the save hold the
    /// session lock, including dependencies skipped at startup.
    pub(super) fn delete_unused_profile(
        &self,
        profile: ProfileId,
        delete: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let shared = self.session_shared();
        let mut windows = shared.sessions();
        if !self.browser.private {
            windows.store(self.window_id, self.session_snapshot());
        }
        let storage = self.session_storage();
        if let Some(storage) = &storage {
            storage.ensure_session_writable()?;
        }
        let mut users = ProfileUsers::of(windows.open(), profile);
        // A page left out of the save after a history clear still holds the profile.
        for tab in self.browser.tabs() {
            if tab.profile() == profile {
                let names = if tab.section() == crate::tab::TabSection::Favourite {
                    &mut users.favourites
                } else {
                    &mut users.tabs
                };
                let name = if tab.title.is_empty() {
                    &tab.url
                } else {
                    &tab.title
                };
                names.push(name.clone());
            }
        }
        let saved = ProfileUsers::of(windows.skipped(), profile);
        users.saved = [saved.spaces, saved.tabs, saved.favourites].concat();
        users.dedup();
        if let Some(message) = users.message() {
            return Err(message);
        }
        delete()?;
        windows.forget_profile(profile.raw());
        if let Some(storage) = storage
            && let Err(error) = storage.save_sessions_for_launch(windows.snapshot(), true)
        {
            elaris_core::log::error!("storage", "cannot save window sessions: {error}");
        }
        Ok(())
    }
}

/// A profile's settings and permissions as its windows see them, read from its configuration the
/// first time anything asks.
fn preferences(services: &ProfileServices) -> (Settings, PermissionStore) {
    let load = services.storage().take_config_load().and_then(Result::ok);
    let shared = services.shared();
    let settings = load.as_ref().map_or_else(Settings::default, |load| {
        AppState::visible_settings(load.settings.clone())
    });
    let permissions = load.map_or_else(PermissionStore::default, |load| load.permissions);
    (
        shared.settings(settings).0,
        shared.permissions(permissions).0,
    )
}

/// What keeps a profile from being deleted. Each list holds names, sorted, each once.
#[derive(Default)]
pub(crate) struct ProfileUsers {
    pub(crate) spaces: Vec<String>,
    pub(crate) tabs: Vec<String>,
    pub(crate) favourites: Vec<String>,
    /// Spaces, tabs and favourites of saved windows this launch did not open.
    pub(crate) saved: Vec<String>,
}

impl ProfileUsers {
    /// What in `windows` uses `profile`: the names of the spaces that open new tabs in it, and
    /// the titles of its tabs and of its favourites.
    fn of<'a>(windows: impl IntoIterator<Item = &'a Session>, profile: ProfileId) -> Self {
        let raw = profile.raw();
        let mut users = Self::default();
        for session in windows {
            users
                .spaces
                .extend(session.spaces_of(raw).map(str::to_owned));
            for (index, tab) in session.tabs.iter().enumerate() {
                if session.profile_of(index) != raw {
                    continue;
                }
                let name = if tab.title.is_empty() {
                    &tab.url
                } else {
                    &tab.title
                };
                if session.favourites.contains(&index) {
                    users.favourites.push(name.clone());
                } else {
                    users.tabs.push(name.clone());
                }
            }
        }
        users.dedup();
        users
    }

    fn dedup(&mut self) {
        for names in [
            &mut self.spaces,
            &mut self.tabs,
            &mut self.favourites,
            &mut self.saved,
        ] {
            names.sort();
            names.dedup();
        }
    }

    /// Says what still uses the profile, or None when nothing does.
    pub(crate) fn message(&self) -> Option<String> {
        const SHOWN: usize = 3;
        let list = |label: &str, names: &[String]| {
            let mut text = names[..names.len().min(SHOWN)].join(", ");
            if names.len() > SHOWN {
                text.push_str(&format!(" and {} more", names.len() - SHOWN));
            }
            (!names.is_empty()).then(|| format!("{label}: {text}."))
        };
        let parts: Vec<String> = [
            list("Spaces", &self.spaces),
            list("Tabs", &self.tabs),
            list("Favourites", &self.favourites),
            list("Saved windows not open now", &self.saved),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| {
            format!(
                "This profile is still in use. {} Give those spaces another profile and close \
                 those tabs first.",
                parts.join(" ")
            )
        })
    }
}

/// Gives the engine session `engine` reaches the profile's site permissions, autoplay, content
/// blocking and forced dark mode, which it otherwise starts from its own saved state.
#[cfg(feature = "ladybird-bridge")]
pub(super) fn send_preferences(
    engine: &Engine,
    settings: &Settings,
    permissions: &PermissionStore,
) {
    engine.send(Command::SetPermissions(permissions.clone()));
    for kind in PermissionKind::ALL {
        if permissions.default_blocked(kind) {
            engine.send(Command::SetPermissionDefault(kind, true));
        }
    }
    let autoplay = permissions
        .autoplay_entries()
        .map(|(origin, policy)| (origin.to_owned(), policy))
        .collect();
    engine.send(Command::SetAutoplay(settings.autoplay, autoplay));
    let blocking = &settings.content_blocking;
    let lists = blocking
        .lists
        .iter()
        .map(|list| list.identifier())
        .collect();
    engine.send(Command::SetContentBlocking(blocking.enabled, lists));
    let sites = settings
        .site_force_dark
        .iter()
        .filter_map(|(host, choice)| choice.enabled().map(|enabled| (host.clone(), enabled)))
        .collect();
    engine.send(Command::SetForceDark(settings.force_dark, sites));
}

/// The windows of a profile's own session file that were saved for that profile. One copied from
/// another profile or container is left out, so it never browses with this profile.
fn owned_by(
    windows: Vec<elaris_session::Session>,
    profile: ProfileId,
) -> Vec<elaris_session::Session> {
    let owner = elaris_session::SessionIdentity {
        profile: profile.raw(),
        container: elaris_core::context::ContainerId::DEFAULT.raw(),
    };
    windows
        .into_iter()
        .filter(|window| {
            let owned = window.identity() == owner;
            if !owned {
                elaris_core::log::warn!(
                    "storage",
                    "skipping a saved window of profile {} that belongs to {:?}",
                    profile.raw(),
                    window.identity()
                );
            }
            owned
        })
        .collect()
}

/// Folds each other profile's own session file, from before every window's session lived in the
/// default profile's, into the first window as spaces of that profile, and into extra windows
/// past the space limit. The files stay on disk and are not read again once the merged file is
/// saved. Whether every profile's file was folded: when one could not be listed, opened or fit,
/// the merged file must not be saved, so the next launch tries again.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn fold_profile_sessions(sessions: &mut Vec<elaris_session::Session>) -> bool {
    let Some(host) = crate::profiles::opened() else {
        return false;
    };
    *sessions = owned_by(std::mem::take(sessions), ProfileId::DEFAULT);
    let profiles = match host.list() {
        Ok(profiles) => profiles,
        Err(error) => {
            elaris_core::log::error!("storage", "cannot list profiles to merge sessions: {error}");
            return false;
        }
    };
    let others = profiles.into_iter().filter(|profile| {
        profile.id != ProfileId::DEFAULT
            && profile.state == elaris_core::profiles::ProfileState::Active
    });
    for profile in others {
        let windows = match host.services(profile.id) {
            Ok(services) if services.storage().ensure_session_writable().is_ok() => owned_by(
                services.storage().take_sessions().unwrap_or_default(),
                profile.id,
            ),
            Ok(_) => return false,
            Err(error) => {
                elaris_core::log::error!(
                    "storage",
                    "cannot open the saved session of profile {}: {error}",
                    profile.id.raw()
                );
                return false;
            }
        };
        for window in windows {
            fold_window(sessions, window, profile.id.raw(), &profile.name);
        }
    }
    true
}

/// Adds `window` to the last of `sessions` as spaces of `profile`. One that does not fit opens
/// as a window of its own, keeping its selection, active space and split.
fn fold_window(
    sessions: &mut Vec<elaris_session::Session>,
    mut window: elaris_session::Session,
    profile: u64,
    name: &str,
) {
    if let Some(last) = sessions.last_mut()
        && last.absorb(&window, profile, name)
    {
        return;
    }
    window.upgrade(name);
    sessions.push(window);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A legacy window that does not fit the first window's spaces opens as a window of its own,
    /// with its selection and no extra space.
    #[test]
    fn folding_past_the_space_limit_opens_another_window() {
        use elaris_session::{Session, SessionIdentity, SessionTab};
        let window = |urls: &[&str], active: usize| {
            let tabs = urls
                .iter()
                .map(|url| SessionTab {
                    url: (*url).into(),
                    title: String::new(),
                    favicon: None,
                    pinned_page: None,
                    custom_title: None,
                })
                .collect();
            let mut window = Session::new(tabs, active);
            window.set_identity(SessionIdentity {
                profile: 2,
                container: elaris_core::context::ContainerId::DEFAULT.raw(),
            });
            window
        };
        let mut sessions = vec![Session::new(Vec::new(), 0)];
        for index in 1..elaris_session::spaces::MAX_SPACES {
            assert!(sessions[0].absorb(&Session::new(Vec::new(), 0), 1, &index.to_string()));
        }
        assert_eq!(sessions[0].spaces.len(), elaris_session::spaces::MAX_SPACES);

        fold_window(
            &mut sessions,
            window(&["https://work.example/", "https://mail.example/"], 1),
            2,
            "Work",
        );
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[1].active_tab, 1);
        assert_eq!(sessions[1].spaces.len(), 1);
        assert_eq!(sessions[1].spaces[0].profile, Some(2));

        fold_window(
            &mut sessions,
            window(&["https://more.example/"], 0),
            2,
            "Work",
        );
        assert_eq!(sessions.len(), 2);
        let urls: Vec<_> = sessions[1]
            .tabs
            .iter()
            .map(|tab| tab.url.as_str())
            .collect();
        assert_eq!(
            urls,
            [
                "https://work.example/",
                "https://mail.example/",
                "https://more.example/"
            ]
        );
        assert_eq!(sessions[1].active_tab, 1);
    }

    #[test]
    fn a_profile_keeps_only_the_saved_windows_that_name_it() {
        let file = br#"{"format":1,"windows":[
            {"version":5,"tabs":[{"url":"https://own.example","title":""}],"active_tab":0,"identity":{"profile":2,"container":1}},
            {"version":5,"tabs":[{"url":"https://default.example","title":""}],"active_tab":0},
            {"version":5,"tabs":[{"url":"https://container.example","title":""}],"active_tab":0,"identity":{"profile":2,"container":3}}
        ]}"#;
        let windows = elaris_session::decode(file).unwrap().unwrap();
        assert_eq!(windows.len(), 3);
        let profile = crate::profiles::other_profile_id();
        let kept = owned_by(windows.clone(), profile);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].tabs[0].url, "https://own.example");
        let kept = owned_by(windows, ProfileId::DEFAULT);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].tabs[0].url, "https://default.example");
    }
}
