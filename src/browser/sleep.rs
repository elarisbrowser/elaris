// SPDX-License-Identifier: GPL-3.0-only

//! Sleeping tabs. Elaris decides which tabs sleep; Ladybird keeps what each holds. A sleeping tab
//! keeps its place, address, title, favicon and zoom, and Ladybird its session history and
//! sessionStorage, but its view is closed, so the engine frees the page's memory. When next shown
//! it gets its history back and loads its current page again.

use std::time::Instant;

use super::Browser;
use crate::engine::{Command, ViewCommand};
use crate::tab::{Applied, Tab, TabId, TabSection};
use elaris_memory_saver::{AwakeReason, Candidate};

impl Tab {
    /// What the tab is doing that closing its view would break or lose.
    pub(crate) fn awake_reasons(&self) -> Vec<AwakeReason> {
        use elaris_core::permissions::PermissionKind;
        let using = |kind: PermissionKind| self.permissions_in_use[kind.index()];
        [
            (self.playing_audio, AwakeReason::PlayingAudio),
            (
                using(PermissionKind::Microphone) || using(PermissionKind::Camera),
                AwakeReason::UsingMicrophone,
            ),
            (using(PermissionKind::Location), AwakeReason::UsingLocation),
            (self.loading, AwakeReason::Loading),
            (self.web_fullscreen, AwakeReason::Fullscreen),
            (
                self.awaiting_close
                    || self.page_dialog.is_some()
                    || self.permission_prompt.is_some()
                    || self.external_url.is_some(),
                AwakeReason::Dialog,
            ),
            // Shown again, a page ended for its memory would grow back to the limit.
            (self.crash.is_some(), AwakeReason::Crashed),
            (self.id().has_open_popup(), AwakeReason::OpenPopup),
        ]
        .into_iter()
        .filter_map(|(applies, reason)| applies.then_some(reason))
        .collect()
    }

    pub(crate) fn busy(&self) -> bool {
        !self.awake_reasons().is_empty()
    }
}

impl Browser {
    /// The background tabs that could sleep, and how long each has gone unseen. Private windows
    /// offer none: closing their last view would end the private session.
    pub(crate) fn sleep_candidates(&self, now: Instant) -> Vec<Candidate<TabId>> {
        if self.private || self.engine.is_none() || self.engine_error.is_some() {
            return Vec::new();
        }
        let visible = self.visible_tabs();
        self.tabs
            .iter()
            .filter(|tab| {
                !tab.is_internal()
                    && !tab.asleep
                    && !tab.engine.sleep_requested
                    && Some(tab.id()) != self.active
                    && !visible.contains(&Some(tab.id()))
                    // A tab that has never loaded holds nothing to free.
                    && tab.engine.pending_load.is_none()
            })
            .map(|tab| Candidate {
                id: tab.id(),
                idle: now.saturating_duration_since(tab.last_seen),
                favourite: tab.section() == TabSection::Favourite,
                busy: tab.busy(),
                memory: None,
            })
            .collect()
    }

    /// Asks the engine to put the tab to sleep. Ladybird has the tab's pages save their state,
    /// checks once more that nothing would break, and answers through [`Self::finish_sleep`].
    pub(crate) fn sleep_tab(&mut self, id: TabId, memory_pressure: bool) -> bool {
        let Some(engine) = self.engine.clone() else {
            return false;
        };
        let Some(tab) = self
            .tab_mut(id)
            .filter(|tab| !tab.is_internal() && !tab.asleep && !tab.engine.sleep_requested)
        else {
            return false;
        };
        tab.engine.sleep_requested = true;
        engine.send(Command::View(id, ViewCommand::Discard { memory_pressure }));
        true
    }

    /// Takes in Ladybird's answer to [`Self::sleep_tab`]. Once it has kept what the tab holds, its
    /// history and sessionStorage among them, the view closes. A tab Ladybird kept loaded, or that
    /// the user came back to meanwhile, stays awake and counts as just seen, so it isn't asked
    /// about again until it has been idle as long once more.
    pub(super) fn finish_sleep(&mut self, id: TabId, kept: bool, blockers: u32) -> bool {
        let Some(engine) = self.engine.clone() else {
            return false;
        };
        let visible = self.visible_tabs().contains(&Some(id)) || self.active == Some(id);
        let Some(tab) = self.tab_mut(id).filter(|tab| tab.engine.sleep_requested) else {
            return false;
        };
        tab.engine.sleep_requested = false;
        let reset = std::mem::take(&mut tab.engine.reset_after_sleep);
        if !kept || visible {
            if kept {
                engine.send(Command::ForgetSleep(id));
            } else {
                tab.kept_awake = AwakeReason::from_ladybird(blockers);
            }
            tab.last_seen = Instant::now();
            return false;
        }
        engine.discard_tab_updates(id);
        engine.send(Command::Close(id));
        tab.close_view(true);
        if reset {
            let _ = self.reset_to_pinned_page(id);
        }
        true
    }

    /// Puts a favourite or pinned tab to sleep as [`Self::sleep_tab`] does, then back on its
    /// pinned page once it sleeps. A tab Ladybird keeps awake stays where it is, as in Zen. A tab
    /// already asked to sleep resets once Ladybird answers.
    pub(crate) fn sleep_tab_on_pinned_page(&mut self, id: TabId) -> bool {
        let pending = self.tab(id).is_some_and(|tab| tab.engine.sleep_requested);
        if !pending && !self.sleep_tab(id, false) {
            return false;
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.engine.reset_after_sleep = true;
        }
        true
    }

    /// Opens every tab's view again after the engine restarted, which closed them all and lost
    /// what Ladybird kept for sleeping tabs. Each tab loads its current address once shown.
    pub(super) fn reopen_after_restart(&mut self) {
        self.dismiss_peek();
        let engine = self.engine.clone();
        for tab in self.tabs.iter_mut().filter(|tab| !tab.is_internal()) {
            if let Some(engine) = &engine {
                engine.discard_tab_updates(tab.id());
            }
            tab.crash = None;
            tab.close_view(false);
        }
    }
}

impl Tab {
    /// Forgets the view the engine had for this tab, which is closed or gone, so the page loads
    /// again when the tab is next shown, from Ladybird's kept history if `restore`.
    pub(super) fn close_view(&mut self, restore: bool) {
        self.asleep = true;
        self.thumbnail = None;
        self.loading = false;
        self.clear_page_hover();
        self.ime_caret = None;
        self.find.invalidate();
        self.accessibility = Default::default();
        self.accessibility_events.clear();
        self.translation = Default::default();
        self.engine = Applied {
            pending_load: Some(self.url.clone()),
            deferred_load: true,
            restore,
            ..Applied::default()
        };
    }
}
