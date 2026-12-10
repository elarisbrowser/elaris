// SPDX-License-Identifier: GPL-3.0-only

//! What this window tells `chrome.tabs` about its tabs, and what it does when an extension asks.

use elaris_extensions::browser::{BrowserEvent, TabInfo};

use super::Browser;
use crate::browser_extensions::state::{self, Action, WindowSnapshot};
use crate::engine::Command;
use crate::tab::{Tab, TabId, TabSection};

impl Browser {
    pub(crate) fn extension_browser_event(&self, event: BrowserEvent) -> bool {
        let Some(engine) = &self.engine else {
            return false;
        };
        engine.send(Command::ExtensionBrowserEvent(event));
        true
    }

    /// Reports a toolbar action gesture to the engine, which revalidates its active tab and permissions.
    pub(crate) fn extension_action_click(
        &self,
        window: u64,
        extension: &str,
        dispatch: bool,
    ) -> bool {
        let Some(tab) = self.active else { return false };
        let Some(engine) = &self.engine else {
            return false;
        };
        if dispatch {
            let Some(generation) = crate::browser_extensions::state::extensions()
                .into_iter()
                .find(|entry| entry.id == extension)
                .map(|entry| entry.generation)
            else {
                return false;
            };
            crate::browser_extensions::state::mark_action_gesture(
                extension,
                generation,
                window,
                tab.raw(),
            );
        }
        engine.send(Command::ExtensionActionClick {
            extension: extension.to_owned(),
            tab,
            dispatch,
        });
        true
    }

    /// Opens a manifest-owned extension popup in a temporary Ladybird view anchored to its
    /// toolbar action. The view shares the browser's engine but never enters the tab list.
    pub(crate) fn extension_action_popup(
        &self,
        window: u64,
        extension: &str,
        url: String,
        anchor: [f32; 4],
        anchor_key: String,
    ) -> bool {
        let Some(tab) = self.active else { return false };
        let Some(engine) = &self.engine else {
            return false;
        };
        let Some(entry) = state::extensions()
            .into_iter()
            .find(|entry| entry.id == extension)
        else {
            return false;
        };
        let action = crate::browser_extensions::action::details(extension, Some(tab.raw()));
        let enabled = action
            .as_ref()
            .is_some_and(|action| action.enabled.unwrap_or(true));
        let configured_popup = action.and_then(|action| action.popup.flatten());
        if !popup_request_allowed(
            PopupRequest {
                extension,
                url: &url,
                anchor_key: &anchor_key,
                anchor,
            },
            PopupPermissions {
                private: self.private,
                private_allowed: entry.private_allowed,
                enabled,
                configured_popup: configured_popup.as_deref(),
            },
        ) {
            return false;
        }
        // This command is queued before view creation so the trusted engine host validates the
        // extension, grants activeTab for this real toolbar gesture, and dispatches no onClicked.
        if !self.extension_action_click(window, extension, false) {
            return false;
        }
        let id = TabId::next();
        crate::browser_extensions::popover::open(crate::browser_extensions::popover::OpenRequest {
            engine: engine.clone(),
            owner: window,
            id,
            surface: crate::engine::Surface::default(),
            private: self.private,
            anchor_key,
            display: self.display,
            url,
            anchor_rect: anchor,
        })
    }

    /// Opens the action's currently configured popup in response to `chrome.action.openPopup()`.
    /// The request is routed to a browser window by the trusted extension action queue.
    pub(crate) fn extension_open_action_popup(&self, window: u64, extension: &str) -> bool {
        let Some(tab) = self.active else { return false };
        let Some(details) = crate::browser_extensions::action::details(extension, Some(tab.raw()))
        else {
            return false;
        };
        let Some(url) = details.popup.flatten() else {
            return false;
        };
        let Some((anchor, anchor_key)) =
            crate::browser_extensions::popover::anchor_for(window, extension)
        else {
            return false;
        };
        self.extension_action_popup(window, extension, url, anchor, anchor_key)
    }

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
            let events = state::tab_events(window, &self.extension_published, &tabs);
            self.extension_published.clone_from(&tabs);
            state::publish(
                window,
                WindowSnapshot {
                    private: self.private,
                    tabs,
                },
            );
            for event in events {
                if let BrowserEvent::TabsRemoved { tab_id, .. } = &event {
                    crate::browser_extensions::action::remove_tab(*tab_id);
                }
                self.extension_browser_event(event);
            }
        }
    }

    /// Does what extensions asked of this window since it last looked.
    pub(crate) fn apply_extension_actions(&mut self, window: u64) {
        for action in state::take_actions(window) {
            match action {
                Action::OpenPopup {
                    extension,
                    context,
                    request,
                    tab,
                } => {
                    let opened = self.active.map(TabId::raw) == Some(tab)
                        && self.extension_open_action_popup(window, &extension);
                    if let Some(engine) = &self.engine {
                        engine.send(Command::ExtensionActionPopupResult {
                            context,
                            request,
                            opened,
                        });
                    }
                }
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

struct PopupRequest<'a> {
    extension: &'a str,
    url: &'a str,
    anchor_key: &'a str,
    anchor: [f32; 4],
}

struct PopupPermissions<'a> {
    private: bool,
    private_allowed: bool,
    enabled: bool,
    configured_popup: Option<&'a str>,
}

fn popup_request_allowed(request: PopupRequest<'_>, permissions: PopupPermissions<'_>) -> bool {
    let expected_prefix = format!("chrome-extension://{}/", request.extension);
    (!permissions.private || permissions.private_allowed)
        && permissions.enabled
        && request.url.starts_with(&expected_prefix)
        && permissions.configured_popup == Some(request.url)
        && (request.anchor_key == "*" || request.anchor_key == request.extension)
        && request.anchor.iter().all(|value| value.is_finite())
        && request.anchor[2] > 0.0
        && request.anchor[3] > 0.0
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

#[cfg(test)]
mod tests {
    use super::{PopupPermissions, PopupRequest, popup_request_allowed};

    const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const URL: &str = "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/popup.html";

    fn request<'a>(url: &'a str, anchor_key: &'a str, anchor: [f32; 4]) -> PopupRequest<'a> {
        PopupRequest {
            extension: ID,
            url,
            anchor_key,
            anchor,
        }
    }

    fn permissions(
        private: bool,
        private_allowed: bool,
        enabled: bool,
        configured_popup: Option<&str>,
    ) -> PopupPermissions<'_> {
        PopupPermissions {
            private,
            private_allowed,
            enabled,
            configured_popup,
        }
    }

    #[test]
    fn popup_requests_need_owned_urls_a_live_action_and_a_real_anchor() {
        let valid = || {
            popup_request_allowed(
                request(URL, ID, [10.0, 20.0, 24.0, 24.0]),
                permissions(false, false, true, Some(URL)),
            )
        };
        assert!(valid());
        assert!(!popup_request_allowed(
            request(
                "chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/popup.html",
                ID,
                [10.0, 20.0, 24.0, 24.0],
            ),
            permissions(false, false, true, Some(URL)),
        ));
        assert!(!popup_request_allowed(
            request(URL, ID, [10.0, 20.0, 24.0, 24.0]),
            permissions(false, false, false, Some(URL)),
        ));
        assert!(!popup_request_allowed(
            request(URL, "another-extension", [10.0, 20.0, 24.0, 24.0]),
            permissions(false, false, true, Some(URL)),
        ));
        assert!(!popup_request_allowed(
            request(URL, ID, [10.0, 20.0, 0.0, 24.0]),
            permissions(false, false, true, Some(URL)),
        ));
    }

    #[test]
    fn private_popups_need_the_private_browsing_grant() {
        assert!(!popup_request_allowed(
            request(URL, ID, [10.0, 20.0, 24.0, 24.0]),
            permissions(true, false, true, Some(URL)),
        ));
        assert!(popup_request_allowed(
            request(URL, "*", [10.0, 20.0, 24.0, 24.0]),
            permissions(true, true, true, Some(URL)),
        ));
    }
}
