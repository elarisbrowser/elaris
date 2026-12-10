// SPDX-License-Identifier: GPL-3.0-only

//! `chrome.tabs` and `chrome.windows`: what an extension may see and do to the browser's tabs and windows.
//!
//! The browser owns its tabs and windows, so this module holds no tab data. [`BrowserHost`] is what the application
//! implements over its real tabs and windows; [`BrowserApi`] is the policy in front of it:
//!
//! * which tabs an extension may *see* (a private tab is invisible to an extension that was not allowed in private
//!   browsing),
//! * which of a tab's fields an extension may *read* (`url`, `pendingUrl`, `title` and `favIconUrl` need the `tabs`
//!   permission, a host permission for the tab's URL, or an `activeTab` grant),
//! * which URLs an extension may *send* a tab to,
//! * the `activeTab` grants themselves ([`ActiveTab`]).
//!
//! The engine's `chrome.tabs`/`chrome.windows` only forward a call (`{"op":"host","api":"tabs","method":"query",
//! "args":[...]}`) over the same channel `chrome.storage` uses; the answer is `{"ok": value}` or `{"error": message}`.
//! Nothing here is decided by the renderer: the caller's identity and whether it is a content script come from the
//! browser process.

use std::collections::HashMap;

use elaris_webext_manifest::{ApiPermission, ExtensionId, MatchPatternSet};
use serde_json::{Map, Value, json};
use url::Url;

use crate::registry::{Extension, Registry};

/// `chrome.tabs.TAB_ID_NONE`.
pub const TAB_ID_NONE: i64 = -1;
/// `chrome.windows.WINDOW_ID_NONE` and `WINDOW_ID_CURRENT`.
pub const WINDOW_ID_NONE: i64 = -1;
pub const WINDOW_ID_CURRENT: i64 = -2;

/// A tab as the browser reports it. Plain data: what an extension may read of it is decided by [`BrowserApi`].
#[derive(Clone, Debug, PartialEq)]
pub struct TabInfo {
    pub id: u64,
    pub window_id: u64,
    pub index: u32,
    pub active: bool,
    pub pinned: bool,
    pub highlighted: bool,
    pub audible: bool,
    pub muted: bool,
    pub discarded: bool,
    pub private: bool,
    pub loading: bool,
    pub url: String,
    pub pending_url: Option<String>,
    pub title: String,
    pub favicon_url: Option<String>,
    pub opener_tab_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
}

impl WindowState {
    fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Minimized => "minimized",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "normal" => Self::Normal,
            "minimized" => Self::Minimized,
            "maximized" => Self::Maximized,
            "fullscreen" => Self::Fullscreen,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u64,
    pub focused: bool,
    pub private: bool,
    pub state: Option<WindowState>,
    pub bounds: Bounds,
}

/// A browser-owned change that the extension host may deliver to a service worker. The `private` bit is carried from
/// the browser snapshot so the controller can filter it against each extension's private-browsing grant.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserEvent {
    TabsActivated {
        tab_id: u64,
        window_id: u64,
        private: bool,
    },
    TabsUpdated {
        tab_id: u64,
        change_info: Value,
        private: bool,
    },
    TabsRemoved {
        tab_id: u64,
        window_id: u64,
        is_window_closing: bool,
        private: bool,
    },
    WindowsFocusChanged {
        window_id: Option<u64>,
        private: bool,
    },
}

/// What `tabs.create` asks for. `url` is already checked by [`BrowserApi`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabCreate {
    pub url: Option<Url>,
    pub window_id: Option<u64>,
    pub index: Option<u32>,
    pub active: bool,
    pub pinned: bool,
    pub opener_tab_id: Option<u64>,
}

/// What `tabs.update` changes; a field left `None` is left alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabUpdate {
    pub url: Option<Url>,
    pub active: Option<bool>,
    pub pinned: Option<bool>,
    pub muted: Option<bool>,
    pub highlighted: Option<bool>,
}

/// What `windows.create` asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowCreate {
    pub urls: Vec<Url>,
    pub focused: bool,
    pub private: bool,
    pub state: Option<WindowState>,
    pub bounds: Bounds,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub left: Option<i32>,
    pub top: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// What `windows.update` changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowUpdate {
    pub focused: Option<bool>,
    pub state: Option<WindowState>,
    pub bounds: Bounds,
}

/// The browser's tabs and windows. Every call names a tab or window that may since have gone: an implementation
/// answers an error rather than panicking, and the message is what the extension's `lastError` carries.
pub trait BrowserHost {
    fn tabs(&self) -> Vec<TabInfo>;
    fn windows(&self) -> Vec<WindowInfo>;
    fn last_focused_window(&self) -> Option<u64>;

    fn create_tab(&mut self, spec: &TabCreate) -> Result<u64, String>;
    fn update_tab(&mut self, tab: u64, update: &TabUpdate) -> Result<(), String>;
    fn remove_tab(&mut self, tab: u64) -> Result<(), String>;
    fn reload_tab(&mut self, tab: u64, bypass_cache: bool) -> Result<(), String>;

    fn create_window(&mut self, spec: &WindowCreate) -> Result<u64, String>;
    fn update_window(&mut self, window: u64, update: &WindowUpdate) -> Result<(), String>;
    fn remove_window(&mut self, window: u64) -> Result<(), String>;
}

/// `activeTab`: temporary access to one tab, given by a user gesture on the extension (its action, say) and ended by
/// leaving the origin it was given for or closing the tab. It reads like a host permission for that origin and tab
/// only.
#[derive(Debug, Default)]
pub struct ActiveTab {
    grants: HashMap<(ExtensionId, u64), Url>,
}

impl ActiveTab {
    /// The user acted on `extension` in `tab`, which shows `url`.
    pub fn grant(&mut self, extension: &ExtensionId, tab: u64, url: &Url) {
        self.grants.insert((extension.clone(), tab), url.clone());
    }

    /// Whether `extension` may read `tab` at `url` through a grant.
    pub fn permits(&self, extension: &ExtensionId, tab: u64, url: &Url) -> bool {
        self.grants
            .get(&(extension.clone(), tab))
            .is_some_and(|granted| granted.origin() == url.origin())
    }

    /// `tab` committed `url`: a grant for another origin ends.
    pub fn navigated(&mut self, tab: u64, url: &Url) {
        self.grants
            .retain(|(_, granted), origin| *granted != tab || origin.origin() == url.origin());
    }

    pub fn tab_closed(&mut self, tab: u64) {
        self.grants.retain(|(_, granted), _| *granted != tab);
    }

    /// The extension was disabled, reloaded or removed.
    pub fn extension_ended(&mut self, extension: &ExtensionId) {
        self.grants.retain(|(granted, _), _| granted != extension);
    }
}

const NO_TAB: &str = "No tab with id: ";
const NO_WINDOW: &str = "No window with id: ";
const INVALID: &str = "Invalid arguments.";

type Answer = Result<Value, String>;

/// The policy and dispatch in front of a [`BrowserHost`].
#[derive(Debug, Default)]
pub struct BrowserApi {
    pub active_tab: ActiveTab,
}

impl BrowserApi {
    /// Builds the policy-redacted `tabs.onUpdated` third argument from the current browser snapshot.
    pub fn updated_event_tab_json(
        &mut self,
        registry: &Registry,
        host: &mut dyn BrowserHost,
        extension: &str,
        tab_id: u64,
        change_info: &Value,
    ) -> Result<(Value, Value), String> {
        let id = ExtensionId::parse(extension).map_err(|_| INVALID.to_owned())?;
        let extension = registry
            .get(&id)
            .filter(|extension| extension.is_enabled())
            .ok_or("Extension context invalidated.")?;
        let call = Call {
            api: self,
            extension,
            host,
        };
        let tab = call.tab(tab_id)?;
        let mut change_info = change_info.clone();
        if !call.may_read(&tab)
            && let Some(changes) = change_info.as_object_mut()
        {
            for key in ["url", "title", "favIconUrl"] {
                changes.remove(key);
            }
        }
        Ok((change_info, call.tab_json(&tab)))
    }

    /// Grants `activeTab` for a trusted toolbar activation and returns its redacted tab details.
    pub fn action_tab_json(
        &mut self,
        registry: &Registry,
        host: &mut dyn BrowserHost,
        extension: &str,
        tab_id: u64,
    ) -> Result<Value, String> {
        let id = ExtensionId::parse(extension).map_err(|_| INVALID.to_owned())?;
        let extension = registry
            .get(&id)
            .filter(|extension| extension.is_enabled())
            .ok_or("Extension context invalidated.")?;
        let private_allowed = extension.grants().allows_private_browsing();
        let tab = host
            .tabs()
            .into_iter()
            .find(|tab| tab.id == tab_id && (!tab.private || private_allowed))
            .ok_or_else(|| format!("{NO_TAB}{tab_id}"))?;
        if !tab.active {
            return Err(format!("Tab with id {tab_id} is not active."));
        }
        if let Ok(url) = Url::parse(&tab.url)
            && matches!(url.scheme(), "http" | "https" | "file")
            && ApiPermission::parse("activeTab")
                .is_ok_and(|permission| extension.grants().allows_api(&permission))
        {
            self.active_tab.grant(&id, tab.id, &url);
        }
        let call = Call {
            api: self,
            extension,
            host,
        };
        Ok(call.tab_json(&tab))
    }

    /// Answers one call from `extension`, as the JSON text sent back: `{"ok": value}` or `{"error": message}`.
    /// `request` is `{"api", "method", "args", "trusted"}`; a content script is never trusted, and gets nothing.
    pub fn handle_json(
        &mut self,
        registry: &Registry,
        host: &mut dyn BrowserHost,
        extension: &str,
        request: &str,
    ) -> String {
        let answer = serde_json::from_str::<Value>(request)
            .map_err(|_| INVALID.to_owned())
            .and_then(|request| self.handle(registry, host, extension, &request));
        match answer {
            Ok(value) => json!({ "ok": value }),
            Err(message) => json!({ "error": message }),
        }
        .to_string()
    }

    pub fn handle(
        &mut self,
        registry: &Registry,
        host: &mut dyn BrowserHost,
        extension: &str,
        request: &Value,
    ) -> Answer {
        let id = ExtensionId::parse(extension).map_err(|_| INVALID.to_owned())?;
        let extension = registry
            .get(&id)
            .filter(|extension| extension.is_enabled())
            .ok_or("Extension context invalidated.")?;
        // Content scripts run in web pages and are the untrusted contexts: they get no browser API.
        if request.get("trusted").and_then(Value::as_bool) != Some(true) {
            return Err("This API is not available in content scripts.".into());
        }
        let method = request.get("method").and_then(Value::as_str);
        let args = request
            .get("args")
            .and_then(Value::as_array)
            .ok_or(INVALID)?;
        let mut call = Call {
            api: self,
            extension,
            host,
        };
        match (request.get("api").and_then(Value::as_str), method) {
            (Some("tabs"), Some("query")) => call.query(args),
            (Some("tabs"), Some("get")) => call.get_tab(args),
            (Some("tabs"), Some("create")) => call.create_tab(args),
            (Some("tabs"), Some("update")) => call.update_tab(args),
            (Some("tabs"), Some("remove")) => call.remove_tabs(args),
            (Some("tabs"), Some("reload")) => call.reload_tab(args),
            (Some("windows"), Some("get")) => call.get_window(args),
            (Some("windows"), Some("getAll")) => call.get_all_windows(args),
            (Some("windows"), Some("getLastFocused")) => call.get_last_focused(args),
            (Some("windows"), Some("create")) => call.create_window(args),
            (Some("windows"), Some("update")) => call.update_window(args),
            (Some("windows"), Some("remove")) => call.remove_window(args),
            _ => Err("This API is not supported.".into()),
        }
    }
}

/// One call in progress.
struct Call<'a> {
    api: &'a mut BrowserApi,
    extension: &'a Extension,
    host: &'a mut dyn BrowserHost,
}

impl Call<'_> {
    fn sees_private(&self) -> bool {
        self.extension.grants().allows_private_browsing()
    }

    /// The tabs the extension may know exist.
    fn visible_tabs(&self) -> Vec<TabInfo> {
        let private = self.sees_private();
        self.host
            .tabs()
            .into_iter()
            .filter(|tab| private || !tab.private)
            .collect()
    }

    fn visible_windows(&self) -> Vec<WindowInfo> {
        let private = self.sees_private();
        self.host
            .windows()
            .into_iter()
            .filter(|window| private || !window.private)
            .collect()
    }

    fn tab(&self, id: u64) -> Result<TabInfo, String> {
        self.visible_tabs()
            .into_iter()
            .find(|tab| tab.id == id)
            .ok_or_else(|| format!("{NO_TAB}{id}"))
    }

    /// Whether the extension may read `tab`'s URL, title and icon.
    fn may_read(&self, tab: &TabInfo) -> bool {
        let grants = self.extension.grants();
        if grants.api_names().iter().any(|name| name == "tabs") {
            return true;
        }
        let Ok(url) = Url::parse(&tab.url) else {
            return false;
        };
        grants.allows_host(&url)
            || self
                .api
                .active_tab
                .permits(self.extension.id(), tab.id, &url)
    }

    fn tab_json(&self, tab: &TabInfo) -> Value {
        let mut object = Map::new();
        object.insert("id".into(), json!(tab.id));
        object.insert("index".into(), json!(tab.index));
        object.insert("windowId".into(), json!(tab.window_id));
        object.insert("groupId".into(), json!(-1));
        object.insert("highlighted".into(), json!(tab.highlighted));
        object.insert("active".into(), json!(tab.active));
        object.insert("pinned".into(), json!(tab.pinned));
        object.insert("audible".into(), json!(tab.audible));
        object.insert("discarded".into(), json!(tab.discarded));
        object.insert("autoDiscardable".into(), json!(true));
        object.insert("mutedInfo".into(), json!({ "muted": tab.muted }));
        object.insert("incognito".into(), json!(tab.private));
        object.insert(
            "status".into(),
            json!(if tab.loading { "loading" } else { "complete" }),
        );
        if let Some(opener) = tab.opener_tab_id {
            object.insert("openerTabId".into(), json!(opener));
        }
        if self.may_read(tab) {
            object.insert("url".into(), json!(tab.url));
            object.insert("title".into(), json!(tab.title));
            if let Some(pending) = &tab.pending_url {
                object.insert("pendingUrl".into(), json!(pending));
            }
            if let Some(icon) = &tab.favicon_url {
                object.insert("favIconUrl".into(), json!(icon));
            }
        }
        Value::Object(object)
    }

    fn window_json(&self, window: &WindowInfo, populate: bool) -> Value {
        let mut object = Map::new();
        object.insert("id".into(), json!(window.id));
        object.insert("focused".into(), json!(window.focused));
        object.insert("incognito".into(), json!(window.private));
        if let Some(state) = window.state {
            object.insert("state".into(), json!(state.name()));
        }
        if let Some(left) = window.bounds.left {
            object.insert("left".into(), json!(left));
        }
        if let Some(top) = window.bounds.top {
            object.insert("top".into(), json!(top));
        }
        if let Some(width) = window.bounds.width {
            object.insert("width".into(), json!(width));
        }
        if let Some(height) = window.bounds.height {
            object.insert("height".into(), json!(height));
        }
        if populate {
            let tabs: Vec<Value> = self
                .visible_tabs()
                .iter()
                .filter(|tab| tab.window_id == window.id)
                .map(|tab| self.tab_json(tab))
                .collect();
            object.insert("tabs".into(), Value::Array(tabs));
        }
        Value::Object(object)
    }

    /// A `windowId` argument, with the special values resolved. The "current" window of a background context is the
    /// last focused one, as in Chromium.
    fn window_id(&self, value: i64) -> Result<u64, String> {
        match value {
            WINDOW_ID_CURRENT => self
                .host
                .last_focused_window()
                .ok_or_else(|| format!("{NO_WINDOW}{value}")),
            id if id >= 0 => Ok(id as u64),
            _ => Err(format!("{NO_WINDOW}{value}")),
        }
    }

    /// A URL an extension may send a tab to. Relative ones are relative to the extension.
    fn destination(&self, text: &str) -> Result<Url, String> {
        let base = Url::parse(&format!("chrome-extension://{}/", self.extension.id()))
            .map_err(|_| INVALID.to_owned())?;
        let url = base
            .join(text)
            .map_err(|_| format!("Invalid url: \"{text}\"."))?;
        let allowed = match url.scheme() {
            "http" | "https" => true,
            "about" => url.as_str() == "about:blank",
            "file" => self.extension.grants().allows_file_access(),
            // Its own pages only; another extension's are not for this one to open.
            "chrome-extension" => url.host_str() == Some(self.extension.id().as_str()),
            _ => false,
        };
        if allowed {
            Ok(url)
        } else {
            Err(format!("Cannot navigate to \"{text}\"."))
        }
    }

    fn query(&mut self, args: &[Value]) -> Answer {
        let filter = args
            .first()
            .and_then(Value::as_object)
            .filter(|_| args.len() == 1)
            .ok_or(INVALID)?;
        let boolean = |name: &str| -> Result<Option<bool>, String> {
            match filter.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(value)) => Ok(Some(*value)),
                Some(_) => Err(INVALID.into()),
            }
        };
        let number = |name: &str| -> Result<Option<i64>, String> {
            match filter.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value.as_i64().map(Some).ok_or_else(|| INVALID.to_owned()),
            }
        };
        let (active, pinned, audible, muted, highlighted, discarded) = (
            boolean("active")?,
            boolean("pinned")?,
            boolean("audible")?,
            boolean("muted")?,
            boolean("highlighted")?,
            boolean("discarded")?,
        );
        let (current, last_focused) = (boolean("currentWindow")?, boolean("lastFocusedWindow")?);
        let window = number("windowId")?;
        let window = window.map(|value| self.window_id(value)).transpose()?;
        if let Some(window) = window {
            self.window(window)?;
        }
        let index = number("index")?;
        let status = match filter.get("status") {
            None | Some(Value::Null) => None,
            Some(Value::String(status)) if status == "loading" || status == "complete" => {
                Some(status.as_str())
            }
            Some(_) => return Err(INVALID.into()),
        };
        let title = match filter.get("title") {
            None | Some(Value::Null) => None,
            Some(Value::String(pattern)) => Some(pattern.as_str()),
            Some(_) => return Err(INVALID.into()),
        };
        let urls = match filter.get("url") {
            None | Some(Value::Null) => None,
            Some(Value::String(one)) => Some(vec![one.as_str()]),
            Some(Value::Array(many)) => Some(
                many.iter()
                    .map(|entry| entry.as_str().ok_or_else(|| INVALID.to_owned()))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => return Err(INVALID.into()),
        };
        let patterns = urls
            .map(|list| {
                MatchPatternSet::parse(list.iter().copied())
                    .map_err(|_| format!("Invalid url pattern '{}'", list.join("', '")))
            })
            .transpose()?;

        // Resolve an explicit window filter before looking at tabs. A missing window is an API error, not an empty
        // result and never a request to use the focused window instead.
        let window = window
            .map(|window| {
                let id = self.window_id(window)?;
                self.window(id).map(|_| id)
            })
            .transpose()?;

        let focused = self.host.last_focused_window();
        let mut found = Vec::new();
        for tab in self.visible_tabs() {
            let in_window = |wanted: Option<u64>| wanted.is_none_or(|id| tab.window_id == id);
            if active.is_some_and(|wanted| wanted != tab.active)
                || pinned.is_some_and(|wanted| wanted != tab.pinned)
                || audible.is_some_and(|wanted| wanted != tab.audible)
                || muted.is_some_and(|wanted| wanted != tab.muted)
                || highlighted.is_some_and(|wanted| wanted != tab.highlighted)
                || discarded.is_some_and(|wanted| wanted != tab.discarded)
                || status.is_some_and(|wanted| (wanted == "loading") != tab.loading)
                || index.is_some_and(|wanted| i64::from(tab.index) != wanted)
            {
                continue;
            }
            if window.is_some_and(|id| id != tab.window_id) {
                continue;
            }
            // `currentWindow` and `lastFocusedWindow` are the same for a background context.
            let wants_focused = current == Some(true) || last_focused == Some(true);
            let wants_other = current == Some(false) || last_focused == Some(false);
            if wants_focused && !in_window(focused) || wants_other && in_window(focused) {
                continue;
            }
            // Filtering on what the extension may not read would reveal it.
            if (patterns.is_some() || title.is_some()) && !self.may_read(&tab) {
                continue;
            }
            if let Some(patterns) = &patterns
                && !Url::parse(&tab.url).is_ok_and(|url| patterns.matches(&url))
            {
                continue;
            }
            if title.is_some_and(|pattern| !title_matches(pattern, &tab.title)) {
                continue;
            }
            found.push(self.tab_json(&tab));
        }
        Ok(Value::Array(found))
    }

    fn get_tab(&mut self, args: &[Value]) -> Answer {
        let id = args
            .first()
            .and_then(Value::as_u64)
            .filter(|_| args.len() == 1)
            .ok_or(INVALID)?;
        Ok(self.tab_json(&self.tab(id)?))
    }

    fn create_tab(&mut self, args: &[Value]) -> Answer {
        let properties = args
            .first()
            .and_then(Value::as_object)
            .filter(|_| args.len() == 1)
            .ok_or(INVALID)?;
        let mut spec = TabCreate {
            active: true,
            ..TabCreate::default()
        };
        if let Some(url) = properties.get("url") {
            spec.url = Some(self.destination(url.as_str().ok_or(INVALID)?)?);
        }
        if let Some(active) = properties.get("active") {
            spec.active = active.as_bool().ok_or(INVALID)?;
        }
        if let Some(pinned) = properties.get("pinned") {
            spec.pinned = pinned.as_bool().ok_or(INVALID)?;
        }
        if let Some(index) = properties.get("index") {
            spec.index = Some(index.as_u64().ok_or(INVALID)? as u32);
        }
        if let Some(window) = properties.get("windowId") {
            let window = self.window_id(window.as_i64().ok_or(INVALID)?)?;
            self.window(window)?;
            spec.window_id = Some(window);
        }
        if let Some(opener) = properties.get("openerTabId") {
            let opener = opener.as_u64().ok_or(INVALID)?;
            self.tab(opener)?;
            spec.opener_tab_id = Some(opener);
        }
        let id = self.host.create_tab(&spec)?;
        // The new tab may not be visible to this extension (a private window it cannot see), which the host avoids by
        // never creating it there; looking it up again is what is reported.
        Ok(self.tab_json(&self.tab(id)?))
    }

    fn update_tab(&mut self, args: &[Value]) -> Answer {
        let (tab, properties) = match args {
            [properties] => (None, properties),
            [Value::Null, properties] => (None, properties),
            [id, properties] => (Some(id.as_u64().ok_or(INVALID)?), properties),
            _ => return Err(INVALID.into()),
        };
        let properties = properties.as_object().ok_or(INVALID)?;
        let tab = match tab {
            Some(id) => self.tab(id)?,
            None => {
                let focused = self.host.last_focused_window();
                self.visible_tabs()
                    .into_iter()
                    .find(|tab| tab.active && Some(tab.window_id) == focused)
                    .ok_or("No active tab.")?
            }
        };
        let mut update = TabUpdate::default();
        if let Some(url) = properties.get("url") {
            update.url = Some(self.destination(url.as_str().ok_or(INVALID)?)?);
        }
        let flag = |name: &str| -> Result<Option<bool>, String> {
            properties
                .get(name)
                .map(|value| value.as_bool().ok_or_else(|| INVALID.to_owned()))
                .transpose()
        };
        update.active = flag("active")?;
        update.pinned = flag("pinned")?;
        update.muted = flag("muted")?;
        update.highlighted = flag("highlighted")?;
        self.host.update_tab(tab.id, &update)?;
        Ok(self.tab_json(&self.tab(tab.id)?))
    }

    fn remove_tabs(&mut self, args: &[Value]) -> Answer {
        let ids: Vec<u64> = match args {
            [Value::Number(id)] => vec![id.as_u64().ok_or(INVALID)?],
            [Value::Array(ids)] => ids
                .iter()
                .map(|id| id.as_u64().ok_or_else(|| INVALID.to_owned()))
                .collect::<Result<_, _>>()?,
            _ => return Err(INVALID.into()),
        };
        // All named tabs are checked before any is closed.
        for id in &ids {
            self.tab(*id)?;
        }
        for id in ids {
            self.host.remove_tab(id)?;
            self.api.active_tab.tab_closed(id);
        }
        Ok(Value::Null)
    }

    fn reload_tab(&mut self, args: &[Value]) -> Answer {
        let (id, properties) = match args {
            [] => (None, None),
            [Value::Number(id)] => (Some(id.as_u64().ok_or(INVALID)?), None),
            [Value::Number(id), Value::Object(properties)] => {
                (Some(id.as_u64().ok_or(INVALID)?), Some(properties))
            }
            [Value::Null, Value::Object(properties)] => (None, Some(properties)),
            _ => return Err(INVALID.into()),
        };
        let bypass = properties
            .and_then(|properties| properties.get("bypassCache"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = match id {
            Some(id) => self.tab(id)?.id,
            None => {
                let focused = self.host.last_focused_window();
                self.visible_tabs()
                    .into_iter()
                    .find(|tab| tab.active && Some(tab.window_id) == focused)
                    .ok_or("No active tab.")?
                    .id
            }
        };
        self.host.reload_tab(id, bypass)?;
        Ok(Value::Null)
    }

    fn window(&self, id: u64) -> Result<WindowInfo, String> {
        self.visible_windows()
            .into_iter()
            .find(|window| window.id == id)
            .ok_or_else(|| format!("{NO_WINDOW}{id}"))
    }

    fn populate(options: Option<&Value>) -> Result<bool, String> {
        match options {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Object(options)) => match options.get("populate") {
                None | Some(Value::Null) => Ok(false),
                Some(Value::Bool(populate)) => Ok(*populate),
                Some(_) => Err(INVALID.into()),
            },
            Some(_) => Err(INVALID.into()),
        }
    }

    fn get_window(&mut self, args: &[Value]) -> Answer {
        let id = args.first().and_then(Value::as_i64).ok_or(INVALID)?;
        let populate = Self::populate(args.get(1))?;
        let window = self.window(self.window_id(id)?)?;
        Ok(self.window_json(&window, populate))
    }

    fn get_all_windows(&mut self, args: &[Value]) -> Answer {
        let populate = Self::populate(args.first())?;
        Ok(Value::Array(
            self.visible_windows()
                .iter()
                .map(|window| self.window_json(window, populate))
                .collect(),
        ))
    }

    fn get_last_focused(&mut self, args: &[Value]) -> Answer {
        let populate = Self::populate(args.first())?;
        let id = self
            .host
            .last_focused_window()
            .ok_or_else(|| format!("{NO_WINDOW}{WINDOW_ID_NONE}"))?;
        let window = self.window(id)?;
        Ok(self.window_json(&window, populate))
    }

    fn bounds(properties: &Map<String, Value>) -> Result<Bounds, String> {
        let int = |name: &str| -> Result<Option<i32>, String> {
            properties
                .get(name)
                .map(|value| {
                    value
                        .as_i64()
                        .and_then(|number| i32::try_from(number).ok())
                        .ok_or_else(|| INVALID.to_owned())
                })
                .transpose()
        };
        let size = |name: &str| -> Result<Option<u32>, String> {
            properties
                .get(name)
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|number| u32::try_from(number).ok())
                        .ok_or_else(|| INVALID.to_owned())
                })
                .transpose()
        };
        Ok(Bounds {
            left: int("left")?,
            top: int("top")?,
            width: size("width")?,
            height: size("height")?,
        })
    }

    fn create_window(&mut self, args: &[Value]) -> Answer {
        let properties = match args {
            [] | [Value::Null] => Map::new(),
            [Value::Object(properties)] => properties.clone(),
            _ => return Err(INVALID.into()),
        };
        let mut spec = WindowCreate {
            focused: true,
            ..WindowCreate::default()
        };
        match properties.get("url") {
            None | Some(Value::Null) => {}
            Some(Value::String(url)) => spec.urls.push(self.destination(url)?),
            Some(Value::Array(urls)) => {
                for url in urls {
                    spec.urls
                        .push(self.destination(url.as_str().ok_or(INVALID)?)?);
                }
            }
            Some(_) => return Err(INVALID.into()),
        }
        if let Some(focused) = properties.get("focused") {
            spec.focused = focused.as_bool().ok_or(INVALID)?;
        }
        if let Some(private) = properties.get("incognito") {
            spec.private = private.as_bool().ok_or(INVALID)?;
            if spec.private && !self.sees_private() {
                return Err(
                    "Can't create incognito window: the extension is not allowed in incognito."
                        .into(),
                );
            }
        }
        if let Some(kind) = properties.get("type")
            && kind.as_str() != Some("normal")
        {
            return Err("Only normal windows are supported.".into());
        }
        if let Some(state) = properties.get("state") {
            spec.state = Some(WindowState::parse(state.as_str().ok_or(INVALID)?).ok_or(INVALID)?);
        }
        spec.bounds = Self::bounds(&properties)?;
        let id = self.host.create_window(&spec)?;
        let window = self.window(id)?;
        Ok(self.window_json(&window, true))
    }

    fn update_window(&mut self, args: &[Value]) -> Answer {
        let [id, Value::Object(properties)] = args else {
            return Err(INVALID.into());
        };
        let id = self.window_id(id.as_i64().ok_or(INVALID)?)?;
        self.window(id)?;
        let mut update = WindowUpdate {
            bounds: Self::bounds(properties)?,
            ..WindowUpdate::default()
        };
        if let Some(focused) = properties.get("focused") {
            update.focused = Some(focused.as_bool().ok_or(INVALID)?);
        }
        if let Some(state) = properties.get("state") {
            update.state = Some(WindowState::parse(state.as_str().ok_or(INVALID)?).ok_or(INVALID)?);
        }
        self.host.update_window(id, &update)?;
        let window = self.window(id)?;
        Ok(self.window_json(&window, false))
    }

    fn remove_window(&mut self, args: &[Value]) -> Answer {
        let id = args
            .first()
            .and_then(Value::as_i64)
            .filter(|_| args.len() == 1)
            .ok_or(INVALID)?;
        let id = self.window_id(id)?;
        self.window(id)?;
        self.host.remove_window(id)?;
        Ok(Value::Null)
    }
}

/// `tabs.query`'s `title`: a pattern in which `*` matches any run of characters.
fn title_matches(pattern: &str, title: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, rest) = parts.split_first().unwrap_or((&"", &[]));
    if !title.starts_with(first) {
        return false;
    }
    let mut position = first.len();
    let Some((last, middle)) = rest.split_last() else {
        return title == *first;
    };
    for part in middle {
        match title[position..].find(part) {
            Some(found) => position += found + part.len(),
            None => return false,
        }
    }
    title.len() >= position + last.len() && title[position..].ends_with(last)
}

#[cfg(test)]
mod tests;
