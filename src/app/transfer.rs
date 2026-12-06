// SPDX-License-Identifier: GPL-3.0-only

//! Coordinates a live tab handoff across independently polled Rune windows. A handoff carries
//! one tab, or every tab of a split, which arrives as the same split.

use std::cell::RefCell;

use elaris_ui::Tx;

use super::{AppState, SESSION_REGISTRY, WINDOW_REGISTRY};
use crate::browser::{Browser, split::Split};
use crate::storage::Session;
use crate::tab::{TabId, TabSection};

thread_local! {
    static TRANSFER: RefCell<Option<Transfer>> = const { RefCell::new(None) };
}

struct Transfer {
    source: u64,
    destination: u64,
    /// One tab, or a whole split's tabs in pane order.
    tabs: Vec<TabId>,
    section: TabSection,
    index: usize,
    phase: Phase,
}

enum Phase {
    Requested {
        runtime: Box<Browser>,
        internal: bool,
    },
    Prepared,
    InTransit(Box<InTransit>),
    Cancelled(Box<InTransit>),
    Committed(Session),
}

struct InTransit {
    browser: Browser,
    source_session: Session,
    /// Where each moved tab sat in the source, by index within its section.
    origins: Vec<Origin>,
    active: Option<TabId>,
    split: Option<Split>,
    /// The parked split the tabs left, to put back if the move fails.
    parked: Option<Split>,
    /// The split a group move carries, rebuilt in the destination.
    group: Option<Split>,
}

struct Origin {
    tab: TabId,
    section: TabSection,
    index: usize,
    deferred_load: bool,
}

impl Transfer {
    fn involves(&self, id: u64) -> bool {
        self.source == id || self.destination == id
    }
}

pub(super) fn in_progress() -> bool {
    TRANSFER.with_borrow(Option::is_some)
}

/// The tabs a drag of `tab` carries to another window: its whole split when the drag holds the
/// split's row, else `tab` alone.
pub(super) fn moving_tabs(browser: &Browser, tab: TabId, grouped: bool) -> Vec<TabId> {
    if grouped {
        browser.split_members(tab)
    } else {
        vec![tab]
    }
}

impl AppState {
    /// Requests a transfer while the source still owns the tabs. Only one handoff is in flight.
    pub(crate) fn request_tab_transfer(
        &self,
        tabs: Vec<TabId>,
        destination: u64,
        section: TabSection,
        index: usize,
    ) -> bool {
        let Some(internal) = tabs
            .iter()
            .map(|tab| self.browser.tab(*tab).map(crate::tab::Tab::is_internal))
            .try_fold(true, |all, internal| Some(all && internal?))
        else {
            return false;
        };
        if tabs.is_empty() || self.window_id == destination || !self.workers_started {
            return false;
        }
        let registered = WINDOW_REGISTRY.get().is_some_and(|registry| {
            let registry = registry
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            [self.window_id, destination].into_iter().all(|id| {
                registry
                    .get(&id)
                    .is_some_and(elaris_ui::WindowHandle::is_ready)
            })
        });
        if !registered {
            return false;
        }
        let accepted = TRANSFER.with_borrow_mut(|pending| {
            if pending.is_some() {
                return false;
            }
            *pending = Some(Transfer {
                source: self.window_id,
                destination,
                tabs,
                section,
                index,
                phase: Phase::Requested {
                    runtime: Box::new(self.browser.transfer_buffer()),
                    internal,
                },
            });
            true
        });
        if accepted {
            crate::engine::wake_all_windows();
        }
        accepted
    }

    pub(super) fn tab_transfer_blocks_session(&self) -> bool {
        TRANSFER.with_borrow(|pending| {
            pending.as_ref().is_some_and(|transfer| {
                transfer.involves(self.window_id)
                    && matches!(transfer.phase, Phase::InTransit(_) | Phase::Cancelled(_))
            })
        })
    }

    pub(crate) fn cancel_tab_transfer(&mut self) -> bool {
        let changed = TRANSFER.with_borrow_mut(|pending| {
            let Some(mut transfer) = pending.take() else {
                return false;
            };
            if !transfer.involves(self.window_id) {
                *pending = Some(transfer);
                return false;
            }
            if matches!(transfer.phase, Phase::Committed(_)) {
                *pending = Some(transfer);
                return false;
            }
            if let Phase::InTransit(mut moved) | Phase::Cancelled(mut moved) = transfer.phase {
                if self.window_id == transfer.source {
                    moved.restore(self);
                } else {
                    transfer.phase = Phase::Cancelled(moved);
                    *pending = Some(transfer);
                }
            }
            true
        });
        if changed {
            super::cross_window_drag::clear(self.window_id);
            crate::engine::wake_all_windows();
        }
        changed
    }

    pub(super) fn closing_tab_transfer(&mut self) {
        self.cancel_tab_transfer();
        TRANSFER.with_borrow_mut(|pending| {
            if pending.as_ref().is_some_and(|transfer| {
                transfer.source == self.window_id && matches!(transfer.phase, Phase::Committed(_))
            }) {
                pending.take();
                self.merged_away = self.browser.tabs().is_empty();
            }
        });
    }

    pub(super) fn advance_tab_transfer(&mut self, tx: &mut Tx) -> bool {
        let preparing_source = TRANSFER.with_borrow(|pending| {
            pending.as_ref().is_some_and(|transfer| {
                transfer.source == self.window_id && matches!(transfer.phase, Phase::Prepared)
            })
        });
        if preparing_source {
            self.persist_session_if_changed();
        }
        let progressed = TRANSFER.with_borrow_mut(|pending| {
            let Some(mut transfer) = pending.take() else {
                return false;
            };
            let id = self.window_id;
            transfer.phase = match transfer.phase {
                Phase::Requested { runtime, internal } if id == transfer.destination => {
                    if !self.workers_started
                        || transfer.tabs.iter().any(|tab| {
                            self.browser
                                .prepare_transfer(
                                    *tab,
                                    transfer.section,
                                    transfer.index,
                                    &runtime,
                                    internal,
                                )
                                .is_err()
                        })
                    {
                        super::cross_window_drag::clear(id);
                        return true;
                    }
                    Phase::Prepared
                }
                Phase::Prepared if id == transfer.source => {
                    let Some(moved) = InTransit::extract(self, &transfer.tabs) else {
                        super::cross_window_drag::clear(id);
                        return true;
                    };
                    Phase::InTransit(Box::new(moved))
                }
                Phase::InTransit(mut moved) if id == transfer.destination => {
                    match moved.commit(
                        self,
                        transfer.source,
                        &transfer.tabs,
                        transfer.section,
                        transfer.index,
                    ) {
                        Ok(()) => {
                            super::detach::committed(self, &transfer.tabs);
                            super::cross_window_drag::finish(self, &transfer.tabs, true, tx);
                            if let Some(window) = WINDOW_REGISTRY.get().and_then(|registry| {
                                registry
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .get(&id)
                                    .cloned()
                            }) {
                                window.focus();
                            }
                            tx.focus_when_shown(
                                crate::ui::viewport::focus_key(&self.browser),
                                false,
                            );
                            Phase::Committed(moved.source_session)
                        }
                        Err(error) => {
                            super::cross_window_drag::finish(self, &transfer.tabs, false, tx);
                            eprintln!("Elaris: {error}");
                            Phase::Cancelled(moved)
                        }
                    }
                }
                Phase::Committed(session) if id == transfer.source => {
                    self.last_saved_session = Some(session);
                    self.saved_session_revision = self.browser.session_revision();
                    self.tab_drag.cancel();
                    if self.browser.tabs().is_empty()
                        && WINDOW_REGISTRY.get().is_some_and(|registry| {
                            registry
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .get(&transfer.destination)
                                .is_some_and(elaris_ui::WindowHandle::is_ready)
                        })
                    {
                        self.merged_away = true;
                        tx.close_window();
                    }

                    return true;
                }
                Phase::InTransit(mut moved) if id == transfer.source => {
                    moved.source_session = self.session_snapshot();
                    transfer.phase = Phase::InTransit(moved);
                    *pending = Some(transfer);
                    return false;
                }
                Phase::Cancelled(mut moved) if id == transfer.source => {
                    moved.restore(self);
                    return true;
                }
                phase => {
                    transfer.phase = phase;
                    *pending = Some(transfer);
                    return false;
                }
            };
            *pending = Some(transfer);
            true
        });
        if progressed {
            crate::engine::wake_all_windows();
        }
        progressed
    }

    fn persist_transfer(&mut self, source: u64, source_session: &Session) -> Result<(), String> {
        // Both windows belong to the same browsing mode. Private handoffs are memory-only.
        if self.browser.private {
            return Ok(());
        }
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let destination_session = self.session_snapshot();
        let mut registry = SESSION_REGISTRY
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut updated = registry.clone();
        if source_session.tabs.is_empty() {
            updated.remove(&source);
        } else {
            updated.insert(source, source_session.clone());
        }
        updated.insert(self.window_id, destination_session.clone());
        let snapshot = updated.values().cloned().collect();
        if source_session.tabs.is_empty() {
            storage.commit_merged_session(snapshot)?;
        } else {
            storage.save_sessions_for_launch(snapshot, true)?;
        }
        *registry = updated;
        self.last_saved_session = Some(destination_session);
        self.saved_session_revision = self.browser.session_revision();
        Ok(())
    }
}

impl InTransit {
    /// Takes `tabs` out of the source. A group must be exactly one split's tabs in pane order.
    fn extract(source: &mut AppState, tabs: &[TabId]) -> Option<Self> {
        let mut origins = tabs
            .iter()
            .map(|&id| {
                let tab = source.browser.tab(id)?;
                let section = tab.section();
                let index = source
                    .browser
                    .section_tabs(section)
                    .position(|tab| tab.id() == id)?;
                Some(Origin {
                    tab: id,
                    section,
                    index,
                    deferred_load: tab.engine.deferred_load,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        // Restoring in index order puts each tab back before the ones that followed it.
        origins.sort_by_key(|origin| origin.index);
        let group = match tabs {
            [_] => None,
            _ => Some(
                source
                    .browser
                    .splits()
                    .find(|split| split.tabs().eq(tabs.iter().copied()))
                    .copied()?,
            ),
        };
        let mut moved = Self {
            browser: source.browser.transfer_buffer(),
            source_session: source.session_snapshot(),
            origins,
            active: source.browser.active_tab().map(crate::tab::Tab::id),
            split: source.browser.split,
            parked: source
                .browser
                .parked_splits
                .iter()
                .find(|split| tabs.iter().any(|tab| split.contains(*tab)))
                .copied(),
            group,
        };
        for origin in &moved.origins {
            if source
                .browser
                .transfer_tab(&mut moved.browser, origin.tab, origin.section, 0)
                .is_err()
            {
                moved.restore(source);
                return None;
            }
        }
        moved.source_session = source.session_snapshot();
        Some(moved)
    }

    fn commit(
        &mut self,
        destination: &mut AppState,
        source: u64,
        tabs: &[TabId],
        section: TabSection,
        index: usize,
    ) -> Result<(), String> {
        let active = destination.browser.active_tab().map(crate::tab::Tab::id);
        let split = destination.browser.split;
        let parked = destination.browser.parked_splits.clone();
        if self.group.is_some() {
            // An open split picker would otherwise take the first arriving tab.
            destination.browser.park_split();
        }
        let result = tabs
            .iter()
            .enumerate()
            .try_for_each(|(offset, tab)| {
                self.browser
                    .transfer_tab(&mut destination.browser, *tab, section, index + offset)
            })
            .map_err(|error| error.to_string())
            .and_then(|()| {
                if let Some(group) = self.group.and_then(|group| group.compacted(None)) {
                    destination.browser.split = Some(group);
                    destination.browser.mark_session_changed();
                    let shown = self.active.filter(|tab| group.contains(*tab));
                    destination.browser.activate_tab(shown.unwrap_or(tabs[0]));
                    destination.browser.trim_splits();
                }
                destination.persist_transfer(source, &self.source_session)
            });
        if let Err(error) = result {
            for &tab in tabs {
                if destination.browser.tab(tab).is_some()
                    && let Err(error) =
                        destination
                            .browser
                            .transfer_tab(&mut self.browser, tab, section, 0)
                {
                    eprintln!(
                        "Elaris: could not put a tab back after a failed transfer: {error:?}"
                    );
                }
            }
            // Removing the tabs can show and park other splits, so both go back as they were.
            destination.browser.split = split;
            destination.browser.parked_splits = parked;
            destination.browser.mark_session_changed();
            if let Some(id) = active {
                destination.browser.activate_tab(id);
            } else {
                destination.browser.clear_active_tab();
            }
            return Err(error);
        }
        Ok(())
    }

    /// Puts every tab still in transit back in the source, with the splits they left.
    fn restore(&mut self, source: &mut AppState) {
        for origin in &self.origins {
            if self.browser.tab(origin.tab).is_none() {
                continue;
            }
            let index = origin
                .index
                .min(source.browser.section_tabs(origin.section).count());
            if let Err(error) =
                self.browser
                    .transfer_tab(&mut source.browser, origin.tab, origin.section, index)
            {
                eprintln!("Elaris: could not restore a tab after a failed transfer: {error:?}");
            }
        }
        let tabs: Vec<TabId> = self.origins.iter().map(|origin| origin.tab).collect();
        if let Some(split) = self
            .split
            .filter(|split| tabs.iter().any(|tab| split.contains(*tab)))
        {
            put_back(&mut source.browser, split, &tabs, true);
        }
        if let Some(parked) = self.parked {
            put_back(&mut source.browser, parked, &tabs, false);
        }
        if let Some(active) = self.active {
            source.browser.activate_tab(active);
        } else {
            source.browser.clear_active_tab();
        }
        for origin in &self.origins {
            if let Some(tab) = source.browser.tab_mut(origin.tab) {
                tab.engine.deferred_load = origin.deferred_load;
            }
        }
    }
}

/// Puts back the split `saved` that the tabs `moved` left, as the current split or a parked one.
/// It replaces what is left of that split, wherever it went meanwhile, and leaves out tabs that
/// closed or joined another split.
fn put_back(browser: &mut Browser, saved: Split, moved: &[TabId], current: bool) {
    let remainder = |split: &Split| {
        split
            .tabs()
            .any(|tab| !moved.contains(&tab) && saved.contains(tab))
    };
    let left = if browser.split.as_ref().is_some_and(remainder) {
        browser.split.take()
    } else {
        browser
            .parked_splits
            .iter()
            .position(remainder)
            .map(|index| browser.parked_splits.remove(index))
    };
    if current {
        browser.park_split();
    }
    let mut original = saved;
    for pane in &mut original.panes {
        if pane.is_some_and(|tab| {
            browser.tab(tab).is_none() || browser.splits().any(|split| split.contains(tab))
        }) {
            *pane = None;
        }
    }
    let restored = original.compacted(None).or(left);
    if current {
        browser.split = restored;
    } else {
        browser.parked_splits.extend(restored);
    }
    // The limit can drop while the tabs are away.
    browser.trim_splits();
    browser.mark_session_changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::Tab;

    fn request(source: &AppState, destination: &AppState, tabs: &[TabId], index: usize) {
        TRANSFER.with_borrow_mut(|pending| {
            assert!(pending.is_none());
            *pending = Some(Transfer {
                source: source.window_id,
                destination: destination.window_id,
                tabs: tabs.to_vec(),
                section: TabSection::Regular,
                index,
                phase: Phase::Requested {
                    runtime: Box::new(source.browser.transfer_buffer()),
                    internal: false,
                },
            });
        });
    }

    fn split_tabs(splits: &[Split]) -> Vec<Vec<TabId>> {
        splits.iter().map(|split| split.tabs().collect()).collect()
    }

    /// Opens an a|b|c split with a 0.3 ratio in `browser`, with b focused.
    fn three_pane_split(browser: &mut Browser) -> [TabId; 3] {
        browser.split_view_limit = 3;
        let [a, b, c] =
            ["a.example", "b.example", "c.example"].map(|url| browser.open_tab(url).unwrap());
        browser.activate_tab(a);
        browser.place_split(b, 1);
        assert!(browser.add_split_pane());
        browser.place_split(c, 2);
        browser.split.as_mut().unwrap().ratio = 0.3;
        browser.activate_tab(b);
        [a, b, c]
    }

    #[test]
    fn a_split_moves_to_another_window_whole_and_shown() {
        let mut source = AppState::new(Some("keep.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        destination.browser.split_view_limit = 3;
        let [a, b, c] = three_pane_split(&mut source.browser);
        request(
            &source,
            &destination,
            &moving_tabs(&source.browser, b, true),
            1,
        );

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        let shown = destination.browser.displayed_split().unwrap();
        assert_eq!(shown.tabs().collect::<Vec<_>>(), [a, b, c]);
        assert_eq!(shown.ratio, 0.3);
        assert_eq!(destination.browser.active_tab().unwrap().id(), b);
        assert!(source.browser.split.is_none());
        assert!(source.browser.parked_splits.is_empty());
        assert!(
            [a, b, c]
                .iter()
                .all(|tab| source.browser.tab(*tab).is_none())
        );
        assert_eq!(source.browser.tabs().len(), 1);
    }

    #[test]
    fn panes_past_the_destination_limit_arrive_as_normal_tabs() {
        let mut source = AppState::new(Some("keep.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let other = destination.browser.active_tab().unwrap().id();
        let [a, b, c] = three_pane_split(&mut source.browser);
        request(
            &source,
            &destination,
            &moving_tabs(&source.browser, b, true),
            0,
        );

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert_eq!(destination.browser.visible_tabs(), [Some(a), Some(b)]);
        assert_eq!(destination.browser.active_tab().unwrap().id(), b);
        assert!(!destination.browser.splits().any(|split| split.contains(c)));
        assert_eq!(
            destination
                .browser
                .tabs()
                .iter()
                .map(Tab::id)
                .collect::<Vec<_>>(),
            [a, b, c, other]
        );
    }

    #[test]
    fn detaching_a_split_row_opens_a_window_holding_that_split() {
        let mut source = AppState::new(Some("keep.example"));
        let mut destination = AppState::new_window();
        destination.workers_started = true;
        destination.browser.split_view_limit = 3;
        let [a, b, c] = three_pane_split(&mut source.browser);
        request(
            &source,
            &destination,
            &moving_tabs(&source.browser, a, true),
            0,
        );

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        let shown = destination.browser.displayed_split().unwrap();
        assert_eq!(shown.tabs().collect::<Vec<_>>(), [a, b, c]);
        assert_eq!(shown.ratio, 0.3);
        assert_eq!(destination.browser.tabs().len(), 3);
        assert_eq!(destination.browser.active_tab().unwrap().id(), b);
    }

    #[test]
    fn a_failed_split_move_leaves_both_windows_as_they_were() {
        let mut source = AppState::new(Some("keep.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        destination.browser.split_view_limit = 3;
        let keep = source.browser.active_tab().unwrap().id();
        let [a, b, c] = three_pane_split(&mut source.browser);
        // Only a move that empties the source saves synchronously, so only it can fail here.
        source.browser.close_tab(keep);
        let destination_tabs: Vec<_> = destination.browser.tabs().iter().map(Tab::id).collect();
        let destination_active = destination.browser.active_tab().unwrap().id();
        let data =
            std::env::temp_dir().join(format!("elaris-failed-group-move-{}", std::process::id()));
        let session_file = data.join("session.json");
        let storage = crate::storage::Storage::open(crate::storage::Paths {
            application_dir: data.clone(),
            profile_dir: data.join("profile"),
            history_file: data.join("history.sqlite"),
            session_file: session_file.clone(),
            download_history_file: data.join("downloads.json"),
            bookmarks_file: data.join("bookmarks.toml"),
            passport_file: data.join("passport.json"),
            config_file: data.join("config.toml"),
        })
        .unwrap();
        // An existing directory prevents the worker from atomically replacing the session file.
        std::fs::create_dir(&session_file).unwrap();
        destination.storage = Some(std::sync::Arc::new(storage));
        request(&source, &destination, &[a, b, c], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        let shown = source.browser.displayed_split().unwrap();
        assert_eq!(shown.tabs().collect::<Vec<_>>(), [a, b, c]);
        assert_eq!(shown.ratio, 0.3);
        assert_eq!(source.browser.active_tab().unwrap().id(), b);
        assert_eq!(
            destination
                .browser
                .tabs()
                .iter()
                .map(Tab::id)
                .collect::<Vec<_>>(),
            destination_tabs
        );
        assert!(destination.browser.split.is_none());
        assert_eq!(
            destination.browser.active_tab().unwrap().id(),
            destination_active
        );
        drop(destination);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_cancelled_split_move_puts_the_whole_parked_split_back() {
        let mut source = AppState::new(Some("keep.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let [a, b, c] = three_pane_split(&mut source.browser);
        source.browser.park_split();
        let other = source.browser.open_tab("d.example").unwrap();
        source.browser.activate_tab(other);
        request(&source, &destination, &[a, b, c], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(source.cancel_tab_transfer());
        assert!(source.browser.split.is_none());
        assert_eq!(split_tabs(&source.browser.parked_splits), [vec![a, b, c]]);
        assert_eq!(source.browser.parked_splits[0].ratio, 0.3);
        assert_eq!(source.browser.active_tab().unwrap().id(), other);
        assert!(destination.browser.tab(a).is_none());
    }

    #[test]
    fn cancelled_handoff_puts_a_whole_parked_split_back() {
        let mut source = AppState::new(Some("one.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let browser = &mut source.browser;
        browser.split_view_limit = 3;
        let [a, b, c, other] = ["a.example", "b.example", "c.example", "d.example"]
            .map(|url| browser.open_tab(url).unwrap());
        browser.place_split(a, 0);
        browser.place_split(b, 1);
        assert!(browser.add_split_pane());
        browser.place_split(c, 2);
        browser.park_split();
        browser.activate_tab(other);
        request(&source, &destination, &[a], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(source.cancel_tab_transfer());
        assert!(source.browser.split.is_none());
        assert_eq!(split_tabs(&source.browser.parked_splits), [vec![a, b, c]]);
        assert_eq!(source.browser.active_tab().unwrap().id(), other);
    }

    #[test]
    fn failed_merge_save_keeps_the_destination_splits() {
        let mut source = AppState::new(Some("one.example"));
        let moved = source.browser.active_tab().unwrap().id();
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let browser = &mut destination.browser;
        let [a, b, c, d] = ["a.example", "b.example", "c.example", "d.example"]
            .map(|url| browser.open_tab(url).unwrap());
        browser.activate_tab(c);
        browser.place_split(d, 1);
        browser.activate_tab(a);
        browser.place_split(b, 1);
        let before = section_index(&destination, c);
        let data =
            std::env::temp_dir().join(format!("elaris-failed-merge-splits-{}", std::process::id()));
        let session_file = data.join("session.json");
        let storage = crate::storage::Storage::open(crate::storage::Paths {
            application_dir: data.clone(),
            profile_dir: data.join("profile"),
            history_file: data.join("history.sqlite"),
            session_file: session_file.clone(),
            download_history_file: data.join("downloads.json"),
            bookmarks_file: data.join("bookmarks.toml"),
            passport_file: data.join("passport.json"),
            config_file: data.join("config.toml"),
        })
        .unwrap();
        // An existing directory prevents the worker from atomically replacing the session file.
        std::fs::create_dir(&session_file).unwrap();
        destination.storage = Some(std::sync::Arc::new(storage));
        request(&source, &destination, &[moved], before);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.browser.tab(moved).is_none());
        assert_eq!(
            split_tabs(destination.browser.split.as_slice()),
            [vec![a, b]]
        );
        assert_eq!(split_tabs(&destination.browser.parked_splits), [vec![c, d]]);
        assert_eq!(destination.browser.active_tab().unwrap().id(), b);
        drop(destination);
        std::fs::remove_dir_all(data).unwrap();
    }

    fn section_index(state: &AppState, tab: TabId) -> usize {
        state
            .browser
            .section_tabs(TabSection::Regular)
            .position(|candidate| candidate.id() == tab)
            .unwrap()
    }

    #[test]
    fn handoff_keeps_the_old_snapshot_until_both_new_owners_can_be_saved_together() {
        let mut source = AppState::new(Some("one.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let (engine, fake) = crate::engine::Engine::fake();
        source.browser.connect(engine.clone());
        destination.browser.connect(engine);
        while fake.commands.try_recv().is_ok() {}
        let data =
            std::env::temp_dir().join(format!("elaris-transfer-session-{}", std::process::id()));
        let paths = crate::storage::Paths {
            application_dir: data.clone(),
            profile_dir: data.join("profile"),
            history_file: data.join("history.sqlite"),
            session_file: data.join("session.json"),
            download_history_file: data.join("downloads.json"),
            bookmarks_file: data.join("bookmarks.toml"),
            passport_file: data.join("passport.json"),
            config_file: data.join("config.toml"),
        };
        let storage = std::sync::Arc::new(crate::storage::Storage::open(paths).unwrap());
        source.storage = Some(storage.clone());
        destination.storage = Some(storage.clone());
        source.persist_session();
        destination.persist_session();
        storage.flush_on_close().unwrap();
        let prior = std::fs::read(data.join("session.json")).unwrap();
        let tab = source.browser.active_tab().unwrap().id();
        let surface = source.browser.tab(tab).unwrap().surface.clone();
        request(&source, &destination, &[tab], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(source.browser.tab(tab).is_none());
        assert!(destination.browser.tab(tab).is_none());
        source.persist_session_if_changed();
        destination.persist_session_if_changed();
        storage.flush_on_close().unwrap();
        assert_eq!(std::fs::read(data.join("session.json")).unwrap(), prior);

        assert!(destination.advance_tab_transfer(tx));
        assert!(!source.cancel_tab_transfer());
        assert!(in_progress());
        source.closing_tab_transfer();
        assert!(source.merged_away);
        assert!(!in_progress());
        source.persist_session();
        assert_eq!(destination.browser.active_tab().unwrap().id(), tab);
        assert_eq!(destination.browser.tab(tab).unwrap().surface, surface);
        assert!(fake.commands.try_iter().all(|command| !matches!(
            command,
            crate::engine::Command::Open(..) | crate::engine::Command::Close(_)
        )));
        storage.flush_on_close().unwrap();
        let json = std::fs::read_to_string(data.join("session.json")).unwrap();
        assert_eq!(json.matches("one.example").count(), 1);
        let sessions = SESSION_REGISTRY.get().unwrap().lock().unwrap();
        assert!(!sessions.contains_key(&source.window_id));
        assert_eq!(
            sessions.get(&destination.window_id),
            Some(&destination.session_snapshot())
        );
        drop(sessions);
        super::super::remove_window_session(source.window_id, &storage);
        super::super::remove_window_session(destination.window_id, &storage);
        storage.flush_on_close().unwrap();
        drop(source);
        drop(destination);
        drop(storage);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn private_tab_handoff_keeps_both_windows_out_of_the_session_registry() {
        let mut source = AppState::new(Some("https://example.com/"));
        let mut destination = AppState::new(Some("https://example.org/"));
        source.browser.private = true;
        destination.browser.private = true;
        destination.workers_started = true;
        let data = std::env::temp_dir().join(format!(
            "elaris-private-transfer-{}-{}",
            std::process::id(),
            destination.window_id
        ));
        let storage = crate::storage::Storage::open(crate::storage::Paths {
            application_dir: data.clone(),
            profile_dir: data.join("profile"),
            history_file: data.join("history.sqlite"),
            session_file: data.join("session.json"),
            download_history_file: data.join("downloads.json"),
            bookmarks_file: data.join("bookmarks.toml"),
            passport_file: data.join("passport.json"),
            config_file: data.join("config.toml"),
        })
        .unwrap();
        destination.storage = Some(std::sync::Arc::new(storage));
        let tab = source.browser.active_tab().unwrap().id();
        request(&source, &destination, &[tab], 1);
        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert_eq!(destination.browser.active_tab().unwrap().id(), tab);

        destination
            .storage
            .as_ref()
            .unwrap()
            .flush_on_close()
            .unwrap();
        assert!(!data.join("session.json").exists());
        if let Some(registry) = SESSION_REGISTRY.get() {
            let registry = registry.lock().unwrap();
            assert!(!registry.contains_key(&source.window_id));
            assert!(!registry.contains_key(&destination.window_id));
        }
        drop(destination);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn failed_merge_save_restores_tab_and_leaves_source_open() {
        let mut source = AppState::new(Some("one.example"));
        let moved = source.browser.active_tab().unwrap().id();
        let moved_surface = source.browser.tab(moved).unwrap().surface.clone();
        let previous = source.session_snapshot();
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let data = std::env::temp_dir().join(format!("elaris-failed-merge-{}", std::process::id()));
        let session_file = data.join("session.json");
        let storage = crate::storage::Storage::open(crate::storage::Paths {
            application_dir: data.clone(),
            profile_dir: data.join("profile"),
            history_file: data.join("history.sqlite"),
            session_file: session_file.clone(),
            download_history_file: session_file.with_file_name("downloads.json"),
            bookmarks_file: data.join("bookmarks.toml"),
            passport_file: session_file.with_file_name("passport.json"),
            config_file: data.join("config.toml"),
        })
        .unwrap();
        // An existing directory prevents the worker from atomically replacing the session file.
        std::fs::create_dir(&session_file).unwrap();
        destination.storage = Some(std::sync::Arc::new(storage));
        request(&source, &destination, &[moved], 1);
        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert_eq!(source.session_snapshot(), previous);
        assert_eq!(source.browser.active_tab().unwrap().id(), moved);
        assert_eq!(source.browser.tab(moved).unwrap().surface, moved_surface);
        assert!(destination.browser.tab(moved).is_none());
        assert!(!source.merged_away);
        assert!(
            session_file.is_dir(),
            "failed save must leave the blocking path intact"
        );
        drop(destination);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn destination_closure_restores_the_original_owner_and_selection() {
        let mut source = AppState::new(Some("one.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let tab = source.browser.active_tab().unwrap().id();
        let previous = source.session_snapshot();
        request(&source, &destination, &[tab], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        destination.closing_tab_transfer();
        assert!(source.tab_transfer_blocks_session());
        assert!(source.advance_tab_transfer(tx));
        assert_eq!(source.browser.active_tab().unwrap().id(), tab);
        assert_eq!(source.session_snapshot(), previous);
        assert!(!source.tab_transfer_blocks_session());
        assert!(destination.browser.tab(tab).is_none());
    }
    #[test]
    fn invalidated_destination_index_rolls_back_the_handoff() {
        let mut source = AppState::new(Some("one.example"));
        let mut destination = AppState::new(Some("two.example"));
        destination.workers_started = true;
        let tab = source.browser.active_tab().unwrap().id();
        let previous = source.session_snapshot();
        let destination_tab = destination.browser.active_tab().unwrap().id();
        request(&source, &destination, &[tab], 1);

        let tx = &mut Tx::default();
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        destination.browser.close_tab(destination_tab);
        assert!(destination.advance_tab_transfer(tx));
        assert!(source.advance_tab_transfer(tx));
        assert_eq!(source.session_snapshot(), previous);
        assert!(destination.browser.tab(tab).is_none());
    }
    #[test]
    fn escape_and_app_deactivation_rollback_a_pending_final_tab_transfer() {
        for escape in [true, false] {
            let mut source = AppState::new(Some("source.example"));
            let mut destination = AppState::new(Some("destination.example"));
            destination.workers_started = true;
            let tab = source.browser.active_tab().unwrap().id();
            let surface = source.browser.tab(tab).unwrap().surface.clone();
            let before = source.session_snapshot();
            let tx = &mut Tx::default();
            request(&source, &destination, &[tab], 1);
            assert!(destination.advance_tab_transfer(tx));
            assert!(source.advance_tab_transfer(tx));
            if escape {
                assert!(crate::shortcuts::on_key(
                    &mut source,
                    &elaris_ui::KeyEvent {
                        key: elaris_ui::Key::Escape,
                        mods: elaris_ui::Mods::default(),
                    },
                    tx
                ));
            } else {
                super::super::lifecycle::cancel_deactivated_drag(&mut source, tx);
            }
            assert!(!in_progress());
            assert!(!source.merged_away);
            assert_eq!(source.session_snapshot(), before);
            assert_eq!(source.browser.tab(tab).unwrap().surface, surface);
            assert!(destination.browser.tab(tab).is_none());
            assert!(source.tab_drag.visual().is_none());
            assert!(!destination.advance_tab_transfer(tx));
        }
    }
}
