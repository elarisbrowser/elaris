// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::GrantPolicy;

/// A browser of two windows: window 1 (focused, normal) with tabs 1 and 2, window 2 (private) with tab 3.
struct Fake {
    tabs: Vec<TabInfo>,
    windows: Vec<WindowInfo>,
    focused: Option<u64>,
    log: Vec<String>,
    next: u64,
}

fn tab(id: u64, window: u64, index: u32, active: bool, url: &str, private: bool) -> TabInfo {
    TabInfo {
        id,
        window_id: window,
        index,
        active,
        pinned: false,
        highlighted: active,
        audible: false,
        muted: false,
        discarded: false,
        private,
        loading: false,
        url: url.into(),
        pending_url: None,
        title: format!("Title {id}"),
        favicon_url: Some(format!("https://icons.test/{id}.png")),
        opener_tab_id: None,
    }
}

fn window(id: u64, private: bool) -> WindowInfo {
    WindowInfo {
        id,
        focused: id == 1,
        private,
        state: Some(WindowState::Normal),
        bounds: Bounds {
            left: Some(10),
            top: Some(20),
            width: Some(800),
            height: Some(600),
        },
    }
}

impl Fake {
    fn new() -> Self {
        Self {
            tabs: vec![
                tab(1, 1, 0, true, "https://a.test/one", false),
                tab(2, 1, 1, false, "https://b.test/two", false),
                tab(3, 2, 0, true, "https://c.test/secret", true),
            ],
            windows: vec![window(1, false), window(2, true)],
            focused: Some(1),
            log: Vec::new(),
            next: 10,
        }
    }
}

impl BrowserHost for Fake {
    fn tabs(&self) -> Vec<TabInfo> {
        self.tabs.clone()
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.windows.clone()
    }
    fn last_focused_window(&self) -> Option<u64> {
        self.focused
    }
    fn create_tab(&mut self, spec: &TabCreate) -> Result<u64, String> {
        self.next += 1;
        let url = spec.url.as_ref().map_or("about:blank", Url::as_str);
        let mut created = tab(
            self.next,
            spec.window_id.or(self.focused).unwrap_or(1),
            9,
            spec.active,
            url,
            false,
        );
        created.pinned = spec.pinned;
        self.log.push(format!("create {url}"));
        self.tabs.push(created);
        Ok(self.next)
    }
    fn update_tab(&mut self, id: u64, update: &TabUpdate) -> Result<(), String> {
        self.log.push(format!("update {id} {update:?}"));
        let tab = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .ok_or("gone")?;
        if let Some(url) = &update.url {
            tab.url = url.to_string();
        }
        if let Some(muted) = update.muted {
            tab.muted = muted;
        }
        Ok(())
    }
    fn remove_tab(&mut self, id: u64) -> Result<(), String> {
        self.log.push(format!("remove {id}"));
        self.tabs.retain(|tab| tab.id != id);
        Ok(())
    }
    fn reload_tab(&mut self, id: u64, bypass: bool) -> Result<(), String> {
        self.log.push(format!("reload {id} {bypass}"));
        Ok(())
    }
    fn create_window(&mut self, spec: &WindowCreate) -> Result<u64, String> {
        self.next += 1;
        self.log.push(format!("create window {}", spec.urls.len()));
        self.windows.push(window(self.next, spec.private));
        Ok(self.next)
    }
    fn update_window(&mut self, id: u64, update: &WindowUpdate) -> Result<(), String> {
        self.log.push(format!("update window {id} {update:?}"));
        Ok(())
    }
    fn remove_window(&mut self, id: u64) -> Result<(), String> {
        self.log.push(format!("remove window {id}"));
        self.windows.retain(|window| window.id != id);
        Ok(())
    }
}

/// A registry with one enabled extension holding `permissions` (API names) and `hosts`.
fn registry(permissions: &[&str], hosts: &[&str], private: bool) -> (Registry, ExtensionId) {
    let directory = tempfile::tempdir().unwrap();
    let manifest = json!({
        "manifest_version": 3, "name": "t", "version": "1",
        "permissions": permissions, "host_permissions": hosts,
    });
    std::fs::write(directory.path().join("manifest.json"), manifest.to_string()).unwrap();
    let mut registry = Registry::default();
    let id = registry
        .install_unpacked(directory.path(), GrantPolicy::Requested)
        .unwrap();
    registry.set_enabled(&id, true).unwrap();
    if private {
        registry.set_private_browsing(&id, true).unwrap();
    }
    // The package is read at install; the directory may go.
    drop(directory);
    (registry, id)
}

fn call(
    api: &mut BrowserApi,
    registry: &Registry,
    host: &mut Fake,
    id: &ExtensionId,
    namespace: &str,
    method: &str,
    args: Value,
) -> Result<Value, String> {
    let request = json!({ "api": namespace, "method": method, "args": args, "trusted": true });
    api.handle(registry, host, id.as_str(), &request)
}

#[test]
fn sensitive_fields_need_the_tabs_permission_a_matching_host_or_an_active_tab_grant() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();

    let (bare, id) = registry(&[], &[], false);
    let tabs = call(
        &mut api,
        &bare,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    // Nothing identifies the page, but the tab is there and its structure is readable.
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    assert!(tabs[0].get("url").is_none() && tabs[0].get("title").is_none());
    assert!(tabs[0].get("favIconUrl").is_none());
    assert_eq!(tabs[0]["active"], true);
    assert_eq!(tabs[0]["status"], "complete");

    let (hosted, id) = registry(&[], &["https://a.test/*"], false);
    let tabs = call(
        &mut api,
        &hosted,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert_eq!(tabs[0]["url"], "https://a.test/one");
    assert!(tabs[1].get("url").is_none(), "b.test is not covered");

    let (with_tabs, id) = registry(&["tabs"], &[], false);
    let tabs = call(
        &mut api,
        &with_tabs,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert_eq!(tabs[1]["url"], "https://b.test/two");
    assert_eq!(tabs[1]["title"], "Title 2");

    // activeTab reads the one tab the user acted on, for the origin it showed, and no other.
    let (active, id) = registry(&["activeTab"], &[], false);
    api.active_tab
        .grant(&id, 2, &Url::parse("https://b.test/two").unwrap());
    let tabs = call(
        &mut api,
        &active,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert!(tabs[0].get("url").is_none());
    assert_eq!(tabs[1]["url"], "https://b.test/two");
    api.active_tab
        .navigated(2, &Url::parse("https://other.test/").unwrap());
    let tabs = call(
        &mut api,
        &active,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert!(tabs[1].get("url").is_none(), "leaving the origin ends it");
}

#[test]
fn a_toolbar_action_grants_active_tab_only_for_an_active_visible_tab() {
    let (registry, id) = registry(&["activeTab"], &[], false);
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let tab = api
        .action_tab_json(&registry, &mut host, id.as_str(), 1)
        .unwrap();
    assert_eq!(tab["url"], "https://a.test/one");

    let other = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "get",
        json!([2]),
    )
    .unwrap();
    assert!(other.get("url").is_none(), "the other tab was not invoked");
    assert!(
        api.action_tab_json(&registry, &mut host, id.as_str(), 2)
            .is_err()
    );
    assert!(
        api.action_tab_json(&registry, &mut host, id.as_str(), 3)
            .is_err(),
        "private tabs are invisible without a private browsing grant"
    );
}

#[test]
fn an_active_tab_grant_ends_with_the_tab_and_the_extension() {
    let mut grants = ActiveTab::default();
    let id = ExtensionId::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let url = Url::parse("https://a.test/x").unwrap();
    grants.grant(&id, 7, &url);
    assert!(grants.permits(&id, 7, &Url::parse("https://a.test/y").unwrap()));
    assert!(!grants.permits(&id, 8, &url));
    assert!(!grants.permits(&id, 7, &Url::parse("http://a.test/x").unwrap()));
    grants.tab_closed(7);
    assert!(!grants.permits(&id, 7, &url));
    grants.grant(&id, 7, &url);
    grants.extension_ended(&id);
    assert!(!grants.permits(&id, 7, &url));
}

#[test]
fn private_tabs_and_windows_do_not_exist_for_an_extension_not_allowed_in_them() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();

    let (outside, id) = registry(&["tabs"], &[], false);
    let tabs = call(
        &mut api,
        &outside,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    assert_eq!(
        call(
            &mut api,
            &outside,
            &mut host,
            &id,
            "tabs",
            "get",
            json!([3])
        ),
        Err("No tab with id: 3".into())
    );
    let windows = call(
        &mut api,
        &outside,
        &mut host,
        &id,
        "windows",
        "getAll",
        json!([]),
    )
    .unwrap();
    assert_eq!(windows.as_array().unwrap().len(), 1);
    assert_eq!(
        call(
            &mut api,
            &outside,
            &mut host,
            &id,
            "windows",
            "get",
            json!([2])
        ),
        Err("No window with id: 2".into())
    );
    assert!(
        call(
            &mut api,
            &outside,
            &mut host,
            &id,
            "tabs",
            "remove",
            json!([3])
        )
        .is_err()
            && host.log.is_empty(),
        "a hidden tab cannot be closed"
    );
    assert!(
        call(
            &mut api,
            &outside,
            &mut host,
            &id,
            "windows",
            "create",
            json!([{ "incognito": true }])
        )
        .is_err()
    );

    let (inside, id) = registry(&["tabs"], &[], true);
    let tabs = call(
        &mut api,
        &inside,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{}]),
    )
    .unwrap();
    assert_eq!(tabs.as_array().unwrap().len(), 3);
    assert_eq!(tabs[2]["incognito"], true);
}

#[test]
fn a_content_script_and_a_disabled_extension_get_nothing() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let (mut registry, id) = registry(&["tabs"], &[], false);
    let untrusted = json!({ "api": "tabs", "method": "query", "args": [{}], "trusted": false });
    assert!(
        api.handle(&registry, &mut host, id.as_str(), &untrusted)
            .is_err()
    );
    let missing = json!({ "api": "tabs", "method": "query", "args": [{}] });
    assert!(
        api.handle(&registry, &mut host, id.as_str(), &missing)
            .is_err()
    );
    registry.set_enabled(&id, false).unwrap();
    assert_eq!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "tabs",
            "query",
            json!([{}])
        ),
        Err("Extension context invalidated.".into())
    );
    assert!(
        api.handle(&registry, &mut host, "not an id", &untrusted)
            .is_err()
    );
}

#[test]
fn query_filters_and_does_not_leak_what_it_may_not_read() {
    let mut api = BrowserApi::default();
    let (bare, id) = registry(&[], &[], false);
    let query = |api: &mut BrowserApi, filter: Value| {
        call(
            api,
            &bare,
            &mut Fake::new(),
            &id,
            "tabs",
            "query",
            json!([filter]),
        )
        .unwrap()
    };
    assert_eq!(
        query(&mut api, json!({ "active": true }))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(query(&mut api, json!({ "index": 1 }))[0]["id"], 2);
    assert_eq!(
        query(&mut api, json!({ "currentWindow": true }))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        query(&mut api, json!({ "windowId": -2 }))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut host = Fake::new();
    assert_eq!(
        call(
            &mut api,
            &bare,
            &mut host,
            &id,
            "tabs",
            "query",
            json!([{ "windowId": 999 }]),
        ),
        Err("No window with id: 999".into())
    );
    assert!(
        call(
            &mut api,
            &bare,
            &mut host,
            &id,
            "tabs",
            "create",
            json!([{ "windowId": 999 }]),
        )
        .is_err(),
        "an explicit missing window cannot silently select a different target"
    );
    // Without access to the URL or title, filtering on them matches nothing, so a probe learns nothing.
    assert!(
        query(&mut api, json!({ "url": "https://a.test/*" }))
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        query(&mut api, json!({ "title": "Title 1" }))
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        call(
            &mut api,
            &bare,
            &mut Fake::new(),
            &id,
            "tabs",
            "query",
            json!([{ "windowId": 999 }]),
        ),
        Err("No window with id: 999".into()),
        "an explicit unknown window ID must not silently become an empty query"
    );

    let (tabs, id) = registry(&["tabs"], &[], false);
    let found = call(
        &mut api,
        &tabs,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{ "url": ["https://b.test/*"] }]),
    )
    .unwrap();
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["id"], 2);
    let found = call(
        &mut api,
        &tabs,
        &mut host,
        &id,
        "tabs",
        "query",
        json!([{ "title": "Title*" }]),
    )
    .unwrap();
    assert_eq!(found.as_array().unwrap().len(), 2);
    assert!(
        call(
            &mut api,
            &tabs,
            &mut host,
            &id,
            "tabs",
            "query",
            json!([{ "url": "bogus" }])
        )
        .is_err()
    );
    assert!(
        call(
            &mut api,
            &tabs,
            &mut host,
            &id,
            "tabs",
            "query",
            json!([{ "active": "yes" }])
        )
        .is_err()
    );
    assert!(call(&mut api, &tabs, &mut host, &id, "tabs", "query", json!([])).is_err());
}

#[test]
fn unknown_window_geometry_and_state_are_omitted() {
    let (registry, id) = registry(&[], &[], false);
    let mut host = Fake::new();
    host.windows[0].state = None;
    host.windows[0].bounds = Bounds::default();
    let value = call(
        &mut BrowserApi::default(),
        &registry,
        &mut host,
        &id,
        "windows",
        "get",
        json!([1]),
    )
    .unwrap();
    for field in ["left", "top", "width", "height", "state"] {
        assert!(
            value.get(field).is_none(),
            "unknown {field} must be omitted"
        );
    }
}

#[test]
fn a_tab_may_only_be_sent_somewhere_an_extension_may_send_it() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let (registry, id) = registry(&["tabs"], &[], false);
    let mut create = |url: &str| {
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "tabs",
            "create",
            json!([{ "url": url }]),
        )
    };
    assert!(create("https://ok.test/").is_ok());
    assert!(create("about:blank").is_ok());
    // Relative to the extension.
    let created = create("page.html").unwrap();
    assert_eq!(created["url"], format!("chrome-extension://{id}/page.html"));
    for refused in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "chrome://settings",
        "about:config",
        "chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/x.html",
    ] {
        assert!(create(refused).is_err(), "{refused}");
    }
    assert!(host.log.iter().all(|entry| !entry.contains("javascript")));
}

#[test]
fn create_update_remove_and_reload_reach_the_host() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let (registry, id) = registry(&["tabs"], &[], false);

    let created = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "create",
        json!([{ "url": "https://n.test/", "active": false, "pinned": true }]),
    )
    .unwrap();
    assert_eq!(created["pinned"], true);
    assert_eq!(created["active"], false);

    let updated = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "update",
        json!([2, { "url": "https://x.test/", "muted": true }]),
    )
    .unwrap();
    assert_eq!(updated["url"], "https://x.test/");
    assert_eq!(updated["mutedInfo"]["muted"], true);
    // Without a tab id the active tab of the focused window is the target.
    let updated = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "update",
        json!([{ "muted": true }]),
    )
    .unwrap();
    assert_eq!(updated["id"], 1);

    call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "reload",
        json!([2, { "bypassCache": true }]),
    )
    .unwrap();
    call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "reload",
        json!([]),
    )
    .unwrap();
    assert!(host.log.contains(&"reload 2 true".to_owned()));
    assert!(host.log.contains(&"reload 1 false".to_owned()));

    // Every named tab must exist before any is closed.
    let before = host.log.len();
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "tabs",
            "remove",
            json!([[1, 99]])
        )
        .is_err()
    );
    assert_eq!(host.log.len(), before);
    api.active_tab
        .grant(&id, 2, &Url::parse("https://x.test/").unwrap());
    call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "tabs",
        "remove",
        json!([[1, 2]]),
    )
    .unwrap();
    assert!(
        !api.active_tab
            .permits(&id, 2, &Url::parse("https://x.test/").unwrap())
    );
    assert_eq!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "tabs",
            "get",
            json!([2])
        ),
        Err("No tab with id: 2".into())
    );
}

#[test]
fn windows_report_and_change_through_the_host() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let (registry, id) = registry(&["tabs"], &[], false);

    let current = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "getLastFocused",
        json!([{ "populate": true }]),
    )
    .unwrap();
    assert_eq!(current["id"], 1);
    assert_eq!(current["focused"], true);
    assert!(current.get("type").is_none());
    assert_eq!(current["tabs"].as_array().unwrap().len(), 2);
    let plain = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "get",
        json!([-2]),
    )
    .unwrap();
    assert!(plain.get("tabs").is_none());

    let created = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "create",
        json!([{ "url": ["https://a.test/", "https://b.test/"], "state": "maximized" }]),
    )
    .unwrap();
    assert_eq!(created["incognito"], false);
    assert!(host.log.contains(&"create window 2".to_owned()));
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "windows",
            "create",
            json!([{ "type": "popup" }])
        )
        .is_err()
    );
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "windows",
            "create",
            json!([{ "url": "javascript:1" }])
        )
        .is_err()
    );

    call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "update",
        json!([1, { "focused": true, "width": 900 }]),
    )
    .unwrap();
    assert!(host.log.iter().any(|entry| entry.starts_with("update window 1") && entry.contains("width: Some(900)")));
    call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "remove",
        json!([1]),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "windows",
            "get",
            json!([1])
        ),
        Err("No window with id: 1".into())
    );
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "windows",
            "get",
            json!([-7])
        )
        .is_err()
    );
}

#[test]
fn windows_omit_geometry_the_host_does_not_know() {
    let mut host = Fake::new();
    host.windows[0].left = None;
    host.windows[0].top = None;
    host.windows[0].width = None;
    host.windows[0].height = None;
    let mut api = BrowserApi::default();
    let (registry, id) = registry(&["tabs"], &[], false);

    let window = call(
        &mut api,
        &registry,
        &mut host,
        &id,
        "windows",
        "get",
        json!([1]),
    )
    .unwrap();
    for field in ["left", "top", "width", "height"] {
        assert!(
            window.get(field).is_none(),
            "unknown {field} must be omitted"
        );
    }
}

#[test]
fn unknown_methods_and_json_are_refused_not_stubbed() {
    let mut host = Fake::new();
    let mut api = BrowserApi::default();
    let (registry, id) = registry(&["tabs"], &[], false);
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "tabs",
            "captureVisibleTab",
            json!([])
        )
        .is_err()
    );
    assert!(
        call(
            &mut api,
            &registry,
            &mut host,
            &id,
            "bookmarks",
            "getTree",
            json!([])
        )
        .is_err()
    );
    let text = api.handle_json(&registry, &mut host, id.as_str(), "not json");
    assert_eq!(text, r#"{"error":"Invalid arguments."}"#);
}

#[test]
fn title_patterns_use_star_as_any_run() {
    assert!(title_matches("Hello", "Hello"));
    assert!(!title_matches("Hello", "Hello!"));
    assert!(title_matches("*", ""));
    assert!(title_matches("He*o", "Hello"));
    assert!(title_matches("*ell*", "Hello"));
    assert!(!title_matches("*ell", "Hello"));
    assert!(!title_matches("Hi*", "Hello"));
    assert!(title_matches("a*b*c", "a--b--c"));
    assert!(!title_matches("a*b*c", "a--c"));
}
