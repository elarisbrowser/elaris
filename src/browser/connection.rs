// SPDX-License-Identifier: GPL-3.0-only

//! Connecting the browser to its engine, and sending commands to the engine.

use super::Browser;
use crate::engine::Engine;
use crate::engine::{Command, ViewCommand};
use crate::tab::{Tab, TabId};
use elaris_core::context::ProfileId;
use elaris_core::profiles::ProfileLease;
use elaris_session::spaces::SpaceId;
use std::sync::Arc;

/// Window policy captured before borrowing the tab list. Every new or reopened page
/// receives the same initial commands, before its first viewport and load.
pub(super) struct ViewSetup {
    private: bool,
    display: elaris::engine_api::DisplayMetadata,
    /// Each profile's default page zoom.
    zoom: Vec<(ProfileId, u16)>,
    accessibility: bool,
}

impl ViewSetup {
    pub(super) fn open(
        &self,
        engine: &crate::engine::CommandBatch<'_>,
        tab: &mut Tab,
        popup: Option<(TabId, u64)>,
    ) {
        let id = tab.id();
        let surface = tab.surface.clone();
        if let Some((source, request)) = popup {
            engine.send(Command::AdoptPopup {
                source,
                request,
                tab: id,
                surface,
                display: self.display,
            });
        } else {
            engine.open(id, surface, self.private, self.display);
        }
        if tab.asleep {
            tab.asleep = false;
            tab.engine.deferred_load = false;
        }
        tab.engine.opened = true;
        let default = self
            .zoom
            .iter()
            .find(|(profile, _)| *profile == tab.profile())
            .map_or(100, |(_, zoom)| *zoom);
        let zoom = tab.zoom_override.unwrap_or(default);
        if zoom != 100 {
            engine.send(Command::View(id, ViewCommand::SetZoom(zoom)));
        }
        if self.accessibility {
            engine.send(Command::View(id, ViewCommand::SetAccessibility(true)));
        }
        if tab.muted {
            engine.send(Command::View(id, ViewCommand::SetMuted(true)));
        }
    }
}

impl Browser {
    pub(super) fn view_setup(&self) -> ViewSetup {
        ViewSetup {
            private: self.private,
            display: self.display,
            zoom: self
                .zoom
                .iter()
                .map(|(profile, zoom)| (*profile, zoom.default))
                .collect(),
            accessibility: self.accessibility,
        }
    }

    /// Sends a command that belongs to the application rather than to this window's profile: the
    /// Task Manager's and the shared filter lists'. The engine still refuses it from a private
    /// window when it would change what persists.
    pub(crate) fn send_application(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.application().send(command);
        }
    }

    pub(crate) fn send_engine(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    /// Paces this window's pages to the display it is on: open ones change now, and later ones
    /// open at it.
    #[cfg_attr(
        not(any(
            elaris_ui = "macos",
            all(elaris_ui = "linux", feature = "ladybird-bridge")
        )),
        allow(dead_code)
    )]
    pub(crate) fn set_display(&mut self, display: elaris::engine_api::DisplayMetadata) {
        if self.display != display {
            self.display = display;
            // The engine accepts views only from their own profile's handle.
            let mut by_profile: std::collections::HashMap<ProfileId, Vec<TabId>> =
                Default::default();
            for tab in self
                .tabs
                .iter()
                .filter(|tab| tab.engine.opened)
                .chain(self.peek.as_ref().map(|peek| &peek.page))
            {
                by_profile.entry(tab.profile()).or_default().push(tab.id());
            }
            for (profile, tabs) in by_profile {
                if let Some(engine) = self.engines.get(&profile) {
                    engine.send(Command::SetDisplay(tabs, display));
                }
            }
        }
    }

    /// Whether pages can open yet: the engine has started and this browser is connected to it.
    pub(crate) fn engine_ready(&self) -> bool {
        self.engine.is_some()
    }

    /// Gives the browser the engine that shows its tabs, opening a view for each.
    #[cfg(any(feature = "ladybird-bridge", test))]
    pub(crate) fn connect(&mut self, engine: Engine) {
        // Whether its views are private is the browser's own, whichever handle it was given.
        let engine = engine.in_mode(self.private);
        self.engine_restarts = engine.restarts();
        self.engines = if self.private {
            std::collections::HashMap::from([(ProfileId::DEFAULT, engine.clone())])
        } else {
            self.profiles
                .iter()
                .map(|(profile, lease)| (*profile, engine.for_profile(*profile, lease.clone())))
                .collect()
        };
        self.engine = self.engines.get(&self.active_profile()).cloned();
        // Ladybird creates each view with its current global appearance. Set it before creating
        // any views, so their initial surface uses the interface's scheme too.
        self.send_color_scheme();
        let visible = self.visible_tabs();
        let setup = self.view_setup();
        for tab in &mut self.tabs {
            let Some(engine) = self.engines.get(&tab.profile()) else {
                continue;
            };
            if !tab.is_internal()
                && !tab.asleep
                && (!tab.engine.deferred_load || visible.contains(&Some(tab.id())))
            {
                setup.open(&engine.batch(), tab, None);
            }
            if tab.is_internal() || !tab.engine.opened {
                continue;
            }
            let Some(request_id) = tab.find.begin_navigation() else {
                continue;
            };
            engine.send(Command::View(
                tab.id(),
                ViewCommand::Find {
                    query: tab.find.query.clone(),
                    request_id,
                },
            ));
        }
    }

    /// The profile `space`'s pages live in. Every space's profile is one this window registered;
    /// the default stands in only for a space the session layer never gave one.
    pub(crate) fn space_profile(&self, space: SpaceId) -> ProfileId {
        let raw = self
            .spaces
            .profile_of(space)
            .unwrap_or(ProfileId::DEFAULT.raw());
        self.profile_by_raw(raw).unwrap_or(ProfileId::DEFAULT)
    }

    /// A registered profile by the number sessions store.
    pub(crate) fn profile_by_raw(&self, raw: u64) -> Option<ProfileId> {
        self.profiles
            .iter()
            .map(|(profile, _)| *profile)
            .find(|profile| profile.raw() == raw)
    }

    pub(crate) fn active_profile(&self) -> ProfileId {
        self.space_profile(self.active_space)
    }

    /// The profiles this window's spaces may use.
    pub(crate) fn profiles(&self) -> impl Iterator<Item = ProfileId> + '_ {
        self.profiles.iter().map(|(profile, _)| *profile)
    }

    /// Lets this window's spaces use `profile`. Once connected, returns the new handle for it, so
    /// the caller can give that profile's session its settings.
    pub(crate) fn add_profile(
        &mut self,
        profile: ProfileId,
        lease: Option<Arc<ProfileLease>>,
    ) -> Option<Engine> {
        if self.private || self.profile_by_raw(profile.raw()).is_some() {
            return None;
        }
        self.profiles.push((profile, lease.clone()));
        let engine = self.engines.values().next()?.for_profile(profile, lease);
        self.engines.insert(profile, engine.clone());
        Some(engine)
    }

    /// Lets go of each profile `keep` rejects that no space, tab, peek, page fetch or running
    /// download uses, with its handle and lease. The profiles let go.
    pub(crate) fn retire_unused_profiles(
        &mut self,
        keep: impl Fn(ProfileId) -> bool,
    ) -> Vec<ProfileId> {
        let in_use = |profile: ProfileId| {
            keep(profile)
                || self
                    .spaces
                    .all()
                    .iter()
                    .any(|space| self.spaces.profile_of(space.id) == Some(profile.raw()))
                || self.tabs.iter().any(|tab| tab.profile() == profile)
                || self
                    .peek
                    .as_ref()
                    .is_some_and(|peek| peek.page.profile() == profile)
                || self.fetches.iter().any(|fetch| fetch.profile() == profile)
                || self
                    .downloads_of(profile)
                    .visible(false)
                    .any(|item| item.status.is_active())
        };
        let retired: Vec<_> = self
            .profiles()
            .filter(|profile| !in_use(*profile))
            .collect();
        self.profiles
            .retain(|(profile, _)| !retired.contains(profile));
        for profile in &retired {
            self.engines.remove(profile);
            self.profile_downloads.remove(profile);
        }
        retired
    }

    /// The handle that reaches `id`'s view: its own profile's.
    pub(crate) fn tab_engine(&self, id: TabId) -> Option<Engine> {
        let profile = self.page(id)?.profile();
        self.engines.get(&profile).cloned()
    }

    /// Makes `profile`'s handle the one commands go through, for one action on a page of that
    /// profile. Returns the handle it replaced, to put back with [`Self::restore_engine`].
    pub(crate) fn engine_as(&mut self, profile: ProfileId) -> Option<Engine> {
        let engine = self.engines.get(&profile).cloned();
        std::mem::replace(&mut self.engine, engine)
    }

    /// Puts back the handle [`Self::engine_as`] replaced.
    pub(crate) fn restore_engine(&mut self, engine: Option<Engine>) {
        self.engine = engine;
    }

    /// The active space's handle, once connected.
    #[cfg_attr(not(feature = "ladybird-bridge"), allow(dead_code))]
    pub(crate) fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    /// Makes `profile` this window's only one, for a window opened in it before it restores or
    /// opens anything.
    pub(crate) fn start_in_profile(
        &mut self,
        profile: ProfileId,
        lease: Option<Arc<ProfileLease>>,
    ) {
        self.profiles = vec![(profile, lease)];
        self.spaces = elaris_session::spaces::Spaces::starting_in(profile.raw());
        self.active_space = self.spaces.first();
    }

    /// Records that the engine cannot run, which every tab shows.
    pub(crate) fn fail(&mut self, error: String) {
        for tab in &mut self.tabs {
            tab.error = Some(error.clone());
            tab.awaiting_close = false;
            tab.page_dialog = None;
            tab.permission_prompt = None;
            tab.external_url = None;
            tab.passkey = None;
            tab.permissions_in_use.fill(false);
            tab.web_fullscreen = false;
        }
        if let Some(peek) = &mut self.peek {
            peek.page.error = Some(error.clone());
            peek.page.permission_prompt = None;
            peek.page.passkey = None;
        }
        self.engine_error = Some(error);
    }

    /// Returns whether the tab needs an asynchronous close decision from the live view.
    pub(crate) fn preflight_close(&mut self, id: TabId) -> bool {
        if self.engine.is_none() || self.engine_error.is_some() {
            return false;
        }
        let engine = self
            .tab(id)
            .and_then(|tab| self.engines.get(&tab.profile()))
            .cloned();
        let Some(tab) = self.tab_mut(id).filter(|tab| {
            !tab.is_internal() && tab.engine.opened && tab.engine.pending_load.is_none()
        }) else {
            return false;
        };
        if !std::mem::replace(&mut tab.awaiting_close, true)
            && let Some(engine) = engine
        {
            engine.send(Command::PreflightClose(id));
        }
        true
    }

    /// Asks the engine to close every page and stop, without waiting for it.
    pub(crate) fn shut_down(&mut self) {
        if let Some(engine) = &self.engine {
            engine.shut_down();
        }
    }

    /// Sends `command` to the tab's view, if the tab is open and there is an engine.
    pub(crate) fn send(&self, id: TabId, command: ViewCommand) {
        if let Some(tab) = self.page(id)
            && let Some(engine) = self.engines.get(&tab.profile())
        {
            if command.invalidates_preview() {
                tab.surface.request_preview_invalidation();
            }
            engine.send(Command::View(id, command));
        }
    }
}
