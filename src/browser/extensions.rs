// SPDX-License-Identifier: GPL-3.0-only

//! What this window tells `chrome.tabs` about its tabs, and what it does when an extension asks.

use elaris_extensions::browser::TabInfo;

use super::Browser;
use crate::browser_extensions::state::{self, Action, WindowSnapshot};
use crate::tab::{Tab, TabId, TabSection};

impl Browser {
    /// Publishes this window's tabs if they changed since the last time.
    pub(crate) fn publish_to_extensions(&mut self, window: u64) {
        let active = self.active;
        let tabs: Vec<TabInfo> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                tab_info(tab, window, index, active == Some(tab.id()), self.private)
            })
            .collect();
        if tabs != self.extension_published {
            self.extension_published.clone_from(&tabs);
            state::publish(
                window,
                WindowSnapshot {
                    private: self.private,
                    tabs,
                },
            );
        }
    }

    /// Does what extensions asked of this window since it last looked.
    pub(crate) fn apply_extension_actions(&mut self, window: u64) {
        for action in state::take_actions(window) {
            match action {
                Action::Create { id, url, active } => {
                    self.extension_ids.push_back(TabId::from_raw(id));
                    let opened = self.open_tab(url.as_deref().unwrap_or("about:blank"));
                    match opened {
                        Ok(opened) if active => self.activate_tab(opened),
                        Ok(_) => {}
                        // The ID is spent either way: it was never to be reused.
                        Err(_) => {
                            self.extension_ids.pop_back();
                        }
                    }
                }
                Action::Navigate { tab, url } => {
                    let _ = self.navigate(TabId::from_raw(tab), &url);
                }
                Action::Activate(tab) => self.activate_tab(TabId::from_raw(tab)),
                Action::SetMuted { tab, muted } => {
                    let id = TabId::from_raw(tab);
                    if self.tab(id).is_some_and(|tab| tab.muted != muted) {
                        self.toggle_muted(id);
                    }
                }
                Action::Remove(tab) => self.close_tab(TabId::from_raw(tab)),
                Action::Reload { tab, bypass_cache } => {
                    let id = TabId::from_raw(tab);
                    if bypass_cache {
                        self.reload_bypassing_cache(id);
                    } else {
                        self.reload(id);
                    }
                }
            }
        }
    }
}

fn tab_info(tab: &Tab, window: u64, index: usize, active: bool, private: bool) -> TabInfo {
    let url = if tab.committed_url.is_empty() {
        tab.url.clone()
    } else {
        tab.committed_url.clone()
    };
    TabInfo {
        id: tab.id().raw(),
        window_id: window,
        index: u32::try_from(index).unwrap_or(u32::MAX),
        active,
        pinned: tab.section() != TabSection::Regular,
        highlighted: active,
        audible: tab.playing_audio,
        muted: tab.muted,
        discarded: tab.asleep,
        private,
        loading: tab.loading,
        url,
        pending_url: (tab.loading && tab.url != tab.committed_url).then(|| tab.url.clone()),
        title: tab.title.clone(),
        favicon_url: None,
        opener_tab_id: None,
    }
}
