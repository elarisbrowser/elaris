// SPDX-License-Identifier: GPL-3.0-only

use crate::browser::folders::{Node, SavedFolder};
use crate::browser::split::Split;
use crate::tab::{Tab, TabId, TabSection};
use elaris_session::spaces::SpaceId;
use elaris_session::{
    PinnedPage, Restore, Session, SessionFolder, SessionIdentity, SessionSplit, SessionTab,
};

use std::sync::Arc;

/// The page an outside launch opened a window with. A later launch of the same link replaces
/// the window while it still shows only that page.
pub(super) struct Launch {
    pub(super) tab: TabId,
    pub(super) link: String,
    pub(super) at: std::time::Instant,
    /// The browser's count of loads the user asked for when the launch opened.
    pub(super) navigations: u64,
    /// The window as the launch opened it.
    pub(super) opened: Session,
}

impl super::AppState {
    pub(super) fn restore_session(&mut self, session: &Session) {
        crate::startup_perf::measure_once("session_restoration", || {
            self.restore_session_inner(session)
        });
    }

    /// The profile and container this window's tabs belong to.
    pub(super) fn session_identity(&self) -> SessionIdentity {
        let owner = self.engine_owner();
        SessionIdentity {
            profile: owner.profile.raw(),
            container: owner.container.raw(),
        }
    }

    /// The part of a saved session this window can restore: every profile it names is opened
    /// for this window's spaces, and the tabs of one that cannot be, such as a deleted profile,
    /// are left out, never browsed with another profile. Leaving any out keeps the session file
    /// as it is. None when nothing is left, or the session belongs to another container.
    pub(super) fn restorable(&mut self, session: &Session) -> Option<Session> {
        let refuse = |state: &Self, what: &str| {
            elaris_core::log::warn!("storage", "refusing to restore {what}");
            if let Some(storage) = state.session_storage() {
                storage.hold_session_file();
            }
        };
        if session.identity().container != self.session_identity().container {
            refuse(self, "a session saved for another container");
            return None;
        }
        let mut session = session.clone();
        let mut kept = false;
        let mut lost = false;
        for profile in session.profiles() {
            if self.represent_profile(profile).is_some() {
                kept = true;
            } else {
                lost = true;
                session.forget_profile(profile);
                session.replace_space_profile(profile);
                refuse(self, &format!("the tabs of unavailable profile {profile}"));
            }
        }
        // Spaces that lost their profile fall back to the default one.
        if lost
            && self
                .represent_profile(elaris_session::spaces::DEFAULT_PROFILE)
                .is_none()
        {
            return None;
        }
        kept.then_some(session)
    }

    fn restore_session_inner(&mut self, session: &Session) {
        let Some(session) = self.restorable(session) else {
            return;
        };
        let session = &session;
        self.restore_spaces(session);
        let spaces = self.browser.spaces().clone();
        let restored = session.restore_tabs(Restore::All, |index, tab, deferred, section| {
            self.restore_tab(
                tab,
                deferred,
                section,
                session.space_of(index, &spaces),
                session.profile_of(index),
            )
        });
        let active = restored
            .get(session.active_tab)
            .copied()
            .flatten()
            .or_else(|| restored.iter().find_map(|tab| *tab));
        self.browser.split = session
            .split
            .as_ref()
            .and_then(|saved| saved.restore(&restored));
        self.restore_parked_splits(session.parked_splits.iter(), &restored);
        self.restore_folders(&session.folders, &restored, true);
        self.browser.trim_splits();
        if session.blank {
            self.browser.show_no_tab();
            return;
        }
        if let Some(active) = active {
            self.browser.activate_tab(active);
        }
    }

    pub(super) fn restore_persistent_tabs(&mut self, session: &Session) {
        crate::startup_perf::measure_once("session_restoration", || {
            self.restore_persistent_tabs_inner(session)
        });
    }

    fn restore_persistent_tabs_inner(&mut self, session: &Session) {
        let Some(session) = self.restorable(session) else {
            return;
        };
        let session = &session;
        self.restore_spaces(session);
        let spaces = self.browser.spaces().clone();
        let restored =
            session.restore_tabs(Restore::Persistent, |index, tab, deferred, section| {
                self.restore_tab(
                    tab,
                    deferred,
                    section,
                    session.space_of(index, &spaces),
                    session.profile_of(index),
                )
            });
        self.browser.clear_active_tab();
        // A blank window shows no tab, so even the split that was on screen waits parked.
        self.restore_parked_splits(
            session.split.iter().chain(&session.parked_splits),
            &restored,
        );
        self.restore_folders(&session.folders, &restored, false);
        self.browser.trim_splits();
    }

    /// Gives the window the spaces the session saved, with the saved one on screen.
    fn restore_spaces(&mut self, session: &Session) {
        let spaces = session.saved_spaces();
        let active = session.active_space.unwrap_or_else(|| spaces.first());
        self.browser.restore_spaces(spaces, active);
    }

    /// Puts the `restored` tabs, by session index, back in their saved folders.
    fn restore_folders(
        &mut self,
        saved: &[SessionFolder],
        restored: &[Option<TabId>],
        keep_regular: bool,
    ) {
        let saved: Vec<SavedFolder> = saved
            .iter()
            .map(|folder| SavedFolder {
                name: folder.name.clone(),
                collapsed: folder.collapsed,
                parent: folder.parent,
                pinned: folder.pinned,
                slot: folder.slot,
                space: folder.space,
                icon: folder.icon,
                color: folder.color,
                tabs: folder
                    .tabs
                    .iter()
                    .filter_map(|index| restored.get(*index).copied().flatten())
                    .collect(),
            })
            .collect();
        self.browser.restore_folders(&saved, keep_regular);
    }

    /// Parks each saved split among its `restored` tabs, by session index.
    fn restore_parked_splits<'a>(
        &mut self,
        saved: impl Iterator<Item = &'a SessionSplit>,
        restored: &[Option<TabId>],
    ) {
        for split in saved.filter_map(|saved| saved.restore(restored)) {
            // A tab belongs to one split; a session that says otherwise keeps the first.
            if !split
                .tabs()
                .any(|tab| self.browser.splits().any(|kept| kept.contains(tab)))
            {
                self.browser.parked_splits.push(split);
            }
        }
    }

    /// Restores a saved tab into `section` of `space`, browsing with the `profile` it was saved
    /// with. Favourites and pinned tabs keep their pinned page, and open on it instead when the
    /// settings ask.
    fn restore_tab(
        &mut self,
        tab: &SessionTab,
        deferred: bool,
        section: TabSection,
        space: SpaceId,
        profile: u64,
    ) -> Option<TabId> {
        let profile = self.browser.profile_by_raw(profile)?;
        let pinned = (section != TabSection::Regular).then(|| {
            tab.pinned_page.clone().unwrap_or_else(|| PinnedPage {
                url: tab.url.clone(),
                title: tab.title.clone(),
                favicon: tab.favicon.clone(),
                landing: None,
            })
        });
        let (url, title, favicon) = match &pinned {
            Some(page) if self.settings.pinned_restore_home => {
                (&page.url, &page.title, &page.favicon)
            }
            _ => (&tab.url, &tab.title, &tab.favicon),
        };
        let favicon = favicon.clone();
        let id = self
            .browser
            .restore_tab_into(url, title, deferred, section, space, profile)
            .ok()?;
        if let Some(restored) = self.browser.tab_mut(id) {
            restored.set_favicon(favicon);
            if pinned.is_some() {
                restored.set_pinned_page(pinned);
            }
            restored.set_custom_title(tab.custom_title.as_deref());
        }
        Some(id)
    }

    /// Whether this window must not write its session. A closed window keeps polling while its
    /// host is hidden, but its views are gone and its saved session is already final.
    pub(super) fn session_persistence_blocked(&self) -> bool {
        self.browser.private
            || self.mini
            || self.pending_detach
            || self.merged_away
            || self.window_was_closed
            || self.tab_transfer_blocks_session()
    }

    pub(crate) fn persist_session_if_changed(&mut self) {
        if self.session_persistence_blocked() {
            return;
        }
        let revision = self.browser.session_revision();
        if revision == self.saved_session_revision {
            return;
        }
        self.retire_unused_profiles();
        let session = self.session_snapshot();
        if self.last_saved_session.as_ref() != Some(&session) {
            self.queue_session(session);
        } else {
            self.saved_session_revision = revision;
        }
    }

    pub(super) fn persist_session(&mut self) {
        if self.session_persistence_blocked() {
            return;
        }
        let session = self.session_snapshot();
        self.queue_session(session);
    }

    pub(super) fn session_snapshot(&self) -> Session {
        let mut favourites = Vec::new();
        let mut pinned = Vec::new();
        let tabs = self
            .browser
            .tabs()
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                match tab.section() {
                    TabSection::Favourite => favourites.push(index),
                    TabSection::Pinned => pinned.push(index),
                    TabSection::Regular => {}
                }
                if let Some(saved) = self
                    .last_saved_session
                    .as_ref()
                    .and_then(|session| session.tabs.get(index))
                    .filter(|saved| {
                        saved.url == tab.url
                            && saved.title == tab.title
                            && saved.favicon == tab.favicon_data
                            && saved.pinned_page.as_ref() == tab.pinned_page()
                            && saved.custom_title.as_deref() == tab.custom_title()
                    })
                {
                    return Arc::clone(saved);
                }
                Arc::new(SessionTab {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    favicon: tab.favicon_data.clone(),
                    pinned_page: tab.pinned_page().cloned(),
                    custom_title: tab.custom_title().map(str::to_owned),
                })
            })
            .collect();
        let active_tab = self
            .browser
            .active_tab()
            .and_then(|active| {
                self.browser
                    .tabs()
                    .iter()
                    .position(|tab| tab.id() == active.id())
            })
            .unwrap_or_default();
        let mut session = Session::new_with_sections(tabs, active_tab, favourites, pinned);
        session.blank = self.browser.active_tab().is_none() && !session.tabs.is_empty();
        // Share one index for all relationships. A flat window needs no map.
        let indices = std::cell::LazyCell::new(|| {
            self.browser
                .tabs()
                .iter()
                .enumerate()
                .map(|(index, tab)| (tab.id(), index))
                .collect::<std::collections::HashMap<_, _>>()
        });
        let tab_index = |id| indices.get(&id).copied();
        let save_split = |split: &Split| SessionSplit::capture(split, tab_index);
        session.split = self.browser.split.as_ref().and_then(save_split);
        session.parked_splits = self
            .browser
            .parked_splits
            .iter()
            .filter_map(save_split)
            .collect();
        session.folders = self.saved_folders(tab_index);
        let tabs = self.browser.tabs();
        session.set_spaces(
            self.browser.spaces(),
            self.browser.active_space(),
            |index| {
                tabs.get(index)
                    .filter(|tab| tab.section() != TabSection::Favourite)
                    .map(Tab::space)
            },
            |index| tabs.get(index).map_or(0, |tab| tab.profile().raw()),
        );
        let shared = self.session_shared();
        let cleared = shared
            .history_cleared
            .read()
            .expect("history cutoff lock poisoned");
        if !cleared.is_empty() {
            session.retain_tabs(|index, owner| {
                cleared
                    .get(&owner)
                    .is_none_or(|time| tabs[index].navigated_at > *time)
            });
        }
        // The launch page may load, redirect and retitle itself. Anything else, a load the user
        // asked for included, makes the window the user's for good.
        let launch = self.launched.take().filter(|launch| {
            self.browser.active_tab().is_some_and(|tab| {
                tab.id() == launch.tab
                    && !tab.left_landing_page
                    && !tab.can_go_back
                    && cleared
                        .get(&tab.profile().raw())
                        .is_none_or(|time| *time <= launch.at)
            }) && self.browser.navigations == launch.navigations
                && session.same_but_launch_page(&launch.opened)
        });
        session.launched = launch.as_ref().map(|launch| launch.link.clone());
        self.launched.set(launch);
        session
    }

    /// The window's folders in sidebar order, so each parent comes before its folders.
    fn saved_folders(&self, tab_index: impl Fn(TabId) -> Option<usize>) -> Vec<SessionFolder> {
        let folders = self.browser.folders();

        folders
            .iter()
            .map(|folder| {
                let parent = self.browser.parent_of(Node::Folder(folder.id));
                let space = self.browser.folder_space(folder.id);
                let siblings = match parent.and_then(|parent| self.browser.folder(parent)) {
                    Some(parent) => parent.children.as_slice(),
                    None => self.browser.space_root(folder.section, space),
                };
                SessionFolder {
                    name: folder.name.clone(),
                    collapsed: folder.collapsed,
                    tabs: folder
                        .children
                        .iter()
                        .filter_map(|node| match node {
                            Node::Tab(tab) => tab_index(*tab),
                            Node::Folder(_) => None,
                        })
                        .collect(),
                    parent: parent
                        .and_then(|parent| folders.iter().position(|other| other.id == parent)),
                    pinned: Some(folder.section == TabSection::Pinned),
                    slot: siblings
                        .iter()
                        .position(|node| *node == Node::Folder(folder.id)),
                    space: Some(space).filter(|space| *space != self.browser.spaces().first()),
                    icon: folder.icon,
                    color: folder.color,
                }
            })
            .collect()
    }

    fn queue_session(&mut self, session: Session) {
        if let Some(storage) = self.session_storage() {
            super::store_window_session(
                &self.session_shared(),
                self.window_id,
                session.clone(),
                &storage,
            );
            self.last_saved_session = Some(session);
        }
        self.saved_session_revision = self.browser.session_revision();
    }
}
