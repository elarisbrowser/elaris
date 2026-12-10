//! Runs `chrome.tabs` and `chrome.windows` from real extension workers in the real engine, answered by the real policy
//! over a stand-in browser of three tabs in two windows (one private).
//!
//! Two extensions run the same worker: one with the `tabs` permission and one with none. What the engine forwards, what
//! the policy lets each see, and what reaches the browser are checked from the worker's report and the stand-in's log.
//!
//! Run: `ladybird_extension_browser RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR`, `EXTENSIONS_DIR` being `examples/extensions`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Ladybird, ProvidedResource};
use elaris_extensions::browser::{
    BrowserHost, TabCreate, TabInfo, TabUpdate, WindowCreate, WindowInfo, WindowState, WindowUpdate,
};
use elaris_extensions::{Controller, GrantPolicy};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const TIMEOUT: Duration = Duration::from_secs(60);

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
        favicon_url: None,
        opener_tab_id: None,
    }
}

/// Window 1 (focused) holds tabs 1 and 2; the private window 2 holds tab 3. Each extension gets a browser of its own, so
/// what one does to its tabs is not seen by the other.
struct Browser {
    tabs: Vec<TabInfo>,
    log: Vec<String>,
}

impl Browser {
    fn new() -> Self {
        Self {
            tabs: vec![
                tab(1, 1, 0, true, "https://a.test/one", false),
                tab(2, 1, 1, false, "https://b.test/two", false),
                tab(3, 2, 0, true, "https://c.test/secret", true),
            ],
            log: Vec::new(),
        }
    }
}

impl BrowserHost for Browser {
    fn tabs(&self) -> Vec<TabInfo> {
        self.tabs.clone()
    }
    fn windows(&self) -> Vec<WindowInfo> {
        [(1, false), (2, true)]
            .map(|(id, private)| WindowInfo {
                id,
                focused: id == 1,
                private,
                state: Some(WindowState::Normal),
                bounds: elaris_extensions::browser::Bounds {
                    left: Some(0),
                    top: Some(0),
                    width: Some(800),
                    height: Some(600),
                },
            })
            .to_vec()
    }
    fn last_focused_window(&self) -> Option<u64> {
        Some(1)
    }
    fn create_tab(&mut self, spec: &TabCreate) -> std::result::Result<u64, String> {
        let url = spec.url.as_ref().map_or("about:blank", |url| url.as_str());
        self.log.push(format!("create {url}"));
        let id = 10 + self.tabs.len() as u64;
        self.tabs.push(tab(id, 1, 9, false, url, false));
        Ok(id)
    }
    fn update_tab(&mut self, id: u64, update: &TabUpdate) -> std::result::Result<(), String> {
        self.log
            .push(format!("update {id} muted={:?}", update.muted));
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.muted = update.muted.unwrap_or(tab.muted);
        }
        Ok(())
    }
    fn remove_tab(&mut self, id: u64) -> std::result::Result<(), String> {
        self.log.push(format!("remove {id}"));
        self.tabs.retain(|tab| tab.id != id);
        Ok(())
    }
    fn reload_tab(&mut self, id: u64, bypass: bool) -> std::result::Result<(), String> {
        self.log.push(format!("reload {id} bypass={bypass}"));
        Ok(())
    }
    fn create_window(&mut self, _: &WindowCreate) -> std::result::Result<u64, String> {
        Err("no".into())
    }
    fn update_window(&mut self, _: u64, _: &WindowUpdate) -> std::result::Result<(), String> {
        Err("no".into())
    }
    fn remove_window(&mut self, _: u64) -> std::result::Result<(), String> {
        Err("no".into())
    }
}

fn expect(condition: bool, what: &str) -> Result {
    if condition {
        println!("ok: {what}");
        Ok(())
    } else {
        Err(format!("FAILED: {what}").into())
    }
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extensions_dir = PathBuf::from(args.next().ok_or("missing extensions directory")?);
    std::fs::create_dir_all(&profile_dir)?;
    let workspace = tempfile::tempdir()?;

    let mut browser = Ladybird::new(Some(&resource_dir), &profile_dir.canonicalize()?, |_, _| {})?;
    let controller = Rc::new(RefCell::new(Controller::default().with_browser_host()));
    let mut ids = Vec::new();
    for name in ["browser-demo", "browser-bare-demo"] {
        let copy = workspace.path().join(name);
        copy_dir(&extensions_dir.join(name), &copy)?;
        let id = controller
            .borrow_mut()
            .install_unpacked(&copy, GrantPolicy::Requested)?;
        controller.borrow_mut().enable(&id)?;
        ids.push(id);
    }

    let reports: Arc<Mutex<HashMap<String, Value>>> = Arc::default();
    let sink = Arc::clone(&reports);
    let served = Rc::clone(&controller);
    browser.set_extension_resource_provider(move |ask| {
        if let Some((_, query)) = ask.url.split_once("/report?") {
            let id = ask
                .url
                .trim_start_matches("chrome-extension://")
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let text = url::form_urlencoded::parse(format!("x={query}").as_bytes())
                .next()
                .map(|(_, text)| text.into_owned())
                .unwrap_or_default();
            sink.lock()
                .unwrap()
                .insert(id, serde_json::from_str(&text).unwrap_or(Value::Null));
            return Some(ProvidedResource {
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"ok".to_vec(),
            });
        }
        provide_resource(served.borrow().registry(), ask)
    })?;

    let stand_ins: Rc<RefCell<HashMap<String, Browser>>> = Rc::default();
    let answering = Rc::clone(&controller);
    let hosts = Rc::clone(&stand_ins);
    browser.set_extension_storage_handler(move |extension, request| {
        let mut hosts = hosts.borrow_mut();
        let host = hosts
            .entry(extension.to_owned())
            .or_insert_with(Browser::new);
        Some(answering.borrow().answer(host, extension, request))
    })?;

    let views = HashMap::new();
    for id in &ids {
        controller.borrow().start_background(
            &mut LadybirdEngine {
                browser: &mut browser,
                views: &views,
            },
            id,
        )?;
    }
    let until = Instant::now() + TIMEOUT;
    while reports.lock().unwrap().len() < ids.len() {
        browser.pump()?;
        if Instant::now() >= until {
            return Err("timed out waiting for the workers' reports".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    let reports = reports.lock().unwrap().clone();
    let with_tabs = &reports[ids[0].as_str()];
    let bare = &reports[ids[1].as_str()];
    for (who, report) in [("tabs permission", with_tabs), ("no permission", bare)] {
        expect(
            report.get("crashed").is_none(),
            &format!("{who}: the worker did not crash"),
        )?;
    }

    // The worker with `tabs`: the private tab does not exist for it, and it reads what the others say.
    expect(
        with_tabs["query"].as_array().map(Vec::len) == Some(2),
        "tabs permission: the private tab is not listed",
    )?;
    expect(
        with_tabs["query"][0]["url"] == "https://a.test/one",
        "tabs permission: a tab's URL is readable",
    )?;
    expect(
        with_tabs["active"].as_array().map(Vec::len) == Some(1),
        "tabs permission: query by active",
    )?;
    expect(with_tabs["byTitle"] == 2, "tabs permission: query by title")?;
    expect(
        with_tabs["gone"] == "No tab with id: 404",
        "tabs permission: a tab that is not there",
    )?;
    expect(
        with_tabs["private"] == "No tab with id: 3",
        "tabs permission: a private tab is not there",
    )?;
    expect(
        with_tabs["created"]["pendingUrl"].is_null()
            || with_tabs["created"]["url"] == "https://created.test/",
        "tabs permission: create answers with the tab",
    )?;
    expect(
        with_tabs["updated"]["mutedInfo"]["muted"] == true,
        "tabs permission: update changes the tab",
    )?;
    expect(
        with_tabs["window"]["id"] == 1 && with_tabs["window"]["tabs"].as_array().is_some(),
        "windows.getLastFocused populates tabs",
    )?;
    expect(
        with_tabs["windows"] == 1,
        "tabs permission: the private window is not listed",
    )?;
    expect(
        with_tabs["script"]
            .as_str()
            .is_some_and(|message| message.starts_with("Cannot navigate")),
        "tabs permission: a javascript: URL is refused",
    )?;
    expect(
        with_tabs["constants"] == json!([-1, -1, -2]),
        "the constants",
    )?;
    expect(
        with_tabs["absent"] == json!(["undefined", "undefined", "undefined"]),
        "what is not implemented is absent, not stubbed",
    )?;

    // The worker with no permission has the same calls and is told nothing about the pages.
    expect(
        bare["query"].as_array().map(Vec::len) == Some(2),
        "no permission: the tabs are there",
    )?;
    expect(
        bare["query"][0].get("url").is_none() && bare["query"][0].get("title").is_none(),
        "no permission: a tab's URL and title are withheld",
    )?;
    expect(
        bare["byTitle"] == 0,
        "no permission: filtering on a title learns nothing",
    )?;

    let log = stand_ins.borrow()[ids[0].as_str()].log.clone();
    expect(
        !log.iter().any(|entry| entry.contains("javascript")),
        "nothing reached the browser for a javascript: URL",
    )?;
    expect(
        log.iter().any(|entry| entry == "reload 1 bypass=true"),
        "reload reaches the browser",
    )?;
    expect(
        log.iter()
            .any(|entry| entry == "create https://created.test/"),
        "create reaches the browser",
    )?;
    drop(browser);
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        std::fs::copy(entry.path(), to.join(entry.file_name()))?;
    }
    Ok(())
}
