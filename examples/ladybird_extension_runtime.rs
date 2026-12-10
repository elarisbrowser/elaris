//! Checks `chrome.runtime` against the real engine, with the real runtime-demo extension: an isolated content script, an
//! extension page and a module service worker message each other through the browser process, and a second extension
//! next to it cannot take part.
//!
//! Everything the contexts saw comes back to a collector on loopback as `/report?who&key&value`, so the checks read plain
//! values and the same extension can be run in Chromium for comparison (`tools/extension-compat`).
//!
//! Run: `ladybird_extension_runtime RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR`
//! where `EXTENSIONS_DIR` holds `runtime-demo` and `runtime-other-demo`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Event, Ladybird, ProvidedResource, WebView, WorkerLimits, WorkerState};
use elaris_extensions::{Controller, DocumentContext, DocumentId, GrantPolicy, Registry};
use elaris_webext_manifest::{ExtensionId, RunAt};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const PAGE: &str =
    "<!doctype html><title>runtime demo</title><body><script>window.pageSecret = 's';</script>";
const MISSING_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
const NO_RESPONSE: &str = "The message port closed before a response was received.";

/// One fact a context sent the collector.
#[derive(Clone, Debug)]
struct Report {
    who: String,
    key: String,
    value: Value,
}

type Reports = Arc<Mutex<Vec<Report>>>;

/// The longest request line the collector reads.
const MAX_REQUEST_LINE: usize = 64 * 1024;

/// Where to write every report as a JSON line, if set, for comparing with `tools/extension-compat/run_chromium.py`.
const EXPORT_VARIABLE: &str = "ELARIS_RUNTIME_REPORTS";

#[derive(Default)]
struct Observed {
    loads: HashMap<u64, u32>,
    committed: HashMap<u64, String>,
    states: HashMap<String, WorkerState>,
}

struct Test {
    browser: Ladybird,
    views: HashMap<u64, WebView>,
    controller: Rc<RefCell<Controller>>,
    observed: Rc<RefCell<Observed>>,
    reports: Reports,
}

impl Test {
    /// What `who` reported under `key`, in order.
    fn all(&self, who: &str, key: &str) -> Vec<Value> {
        self.reports
            .lock()
            .unwrap()
            .iter()
            .filter(|report| report.who == who && report.key == key)
            .map(|report| report.value.clone())
            .collect()
    }

    /// The `n`th report of `who` under `key`.
    fn nth(&self, who: &str, key: &str, n: usize) -> Result<Value> {
        self.all(who, key)
            .get(n)
            .cloned()
            .ok_or_else(|| format!("{who} reported no {key} #{n}").into())
    }

    fn pump_for(&mut self, duration: Duration) -> Result {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Result {
        let until = Instant::now() + Duration::from_secs(30);
        while !done(self) {
            if Instant::now() >= until {
                return Err(format!("timed out waiting for {what}").into());
            }
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn wait_for_report(&mut self, who: &str, key: &str, count: usize) -> Result {
        let (who, key) = (who.to_owned(), key.to_owned());
        self.wait_until(&format!("{who} {key} x{count}"), |test| {
            test.all(&who, &key).len() >= count
        })
    }

    fn wait_for_state(&mut self, extension: &ExtensionId, state: WorkerState) -> Result {
        let id = extension.to_string();
        self.wait_until(&format!("a worker to be {state:?}"), |test| {
            test.observed.borrow().states.get(&id) == Some(&state)
        })
    }

    fn start(&mut self, id: &ExtensionId) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.borrow().start_background(&mut engine, id)?;
        Ok(())
    }

    fn loads(&self, view: u64) -> u32 {
        self.observed
            .borrow()
            .loads
            .get(&view)
            .copied()
            .unwrap_or(0)
    }

    /// Loads `url`, then does what the browser does when a document finishes loading: asks the extension runtime what to
    /// run in it.
    fn visit(&mut self, view: u64, url: &str) -> Result {
        let before = self.loads(view);
        self.views.get_mut(&view).ok_or("no such view")?.load(url)?;
        self.wait_until(url, |test| test.loads(view) > before)?;
        let committed = self.observed.borrow().committed[&view].clone();
        if committed.starts_with("chrome-extension:") {
            return Ok(());
        }
        let (namespace, local) = self.views[&view].document_id()?;
        let document = DocumentContext {
            id: DocumentId { namespace, local },
            url: Url::parse(&committed)?,
            is_private: false,
            is_top_frame: true,
        };
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        let skipped = self.controller.borrow().document_reached(
            &mut engine,
            view,
            &document,
            RunAt::DocumentIdle,
        );
        match skipped.first() {
            Some(skipped) => {
                Err(format!("{} could not run: {}", skipped.extension, skipped.error).into())
            }
            None => Ok(()),
        }
    }
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extensions_dir = PathBuf::from(args.next().ok_or("missing extensions directory")?);
    std::fs::create_dir_all(&profile_dir)?;

    let reports: Reports = Arc::default();
    let server = Server::start(Arc::clone(&reports))?;

    // The harness's own copies: the contexts are told where to report, and the second extension whom to try to reach.
    let workspace = tempfile::tempdir()?;
    let demo_dir = workspace.path().join("runtime-demo");
    let other_dir = workspace.path().join("runtime-other-demo");
    copy_dir(&extensions_dir.join("runtime-demo"), &demo_dir)?;
    copy_dir(&extensions_dir.join("runtime-other-demo"), &other_dir)?;
    let report_url = server.url("/report");

    let observed = Rc::new(RefCell::new(Observed::default()));
    let sink = Rc::clone(&observed);
    let mut browser = Ladybird::new(
        Some(&resource_dir),
        &profile_dir.canonicalize()?,
        move |view, event| {
            let mut seen = sink.borrow_mut();
            match event {
                Event::Loading(false) => *seen.loads.entry(view).or_default() += 1,
                Event::NavigationCommitted(url) => {
                    seen.committed.insert(view, url);
                }
                Event::ExtensionWorker {
                    extension, state, ..
                } => {
                    seen.states.insert(extension, state);
                }
                _ => {}
            }
        },
    )?;
    let mut views = HashMap::new();
    for id in [1, 2] {
        let mut view = browser.create_view(id, 60.0)?;
        view.resize(800, 600, 1.0)?;
        views.insert(id, view);
    }

    let controller = Rc::new(RefCell::new(Controller::default()));
    let demo_id = controller
        .borrow_mut()
        .install_unpacked(&demo_dir, GrantPolicy::Requested)?;
    let other_id = controller
        .borrow_mut()
        .install_unpacked(&other_dir, GrantPolicy::Requested)?;
    // Content scripts report to the collector over HTTP. An extension's own contexts report to a URL of their own package,
    // which the provider below records: the engine does not let an extension's process make network requests yet.
    for (dir, id) in [(&demo_dir, &demo_id), (&other_dir, &other_id)] {
        std::fs::write(
            dir.join("config.js"),
            format!(
                "globalThis.PROBE_REPORT_URL = '{report_url}';\nglobalThis.PROBE_EXTENSION_REPORT_URL = 'chrome-extension://{id}/report';\n"
            ),
        )?;
    }
    std::fs::write(
        other_dir.join("target.js"),
        format!("export const target = '{demo_id}';\n"),
    )?;
    let served = Rc::clone(&controller);
    let sink = Arc::clone(&reports);
    browser.set_extension_resource_provider(move |ask| {
        if let Some((_, query)) = ask.url.split_once("/report?") {
            record(&sink, query);
            return Some(ProvidedResource {
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"ok".to_vec(),
            });
        }
        provide_resource(served.borrow().registry(), ask)
    })?;
    let mut test = Test {
        browser,
        views,
        controller,
        observed,
        reports,
    };
    let demo = demo_id.to_string();
    let page = server.url("/");

    check(
        "a new install delivers onInstalled once, and no onStartup",
        || {
            test.controller.borrow_mut().enable(&demo_id)?;
            test.controller.borrow_mut().enable(&other_id)?;
            test.start(&demo_id)?;
            test.start(&other_id)?;
            test.wait_for_report("worker", "onInstalled", 1)?;
            test.wait_for_report("other", "onInstalled", 1)?;
            test.wait_for_report("worker", "send-with-no-other-context", 1)?;
            expect(
                test.nth("worker", "onInstalled", 0)?,
                json!({ "reason": "install" }),
            )?;
            expect(test.all("worker", "worker-start").len(), 1)?;
            expect(test.all("worker", "onStartup").len(), 0)
        },
    )?;

    check(
        "a worker with no other context open finds nobody to message",
        || {
            expect(
                test.nth("worker", "send-with-no-other-context", 0)?,
                json!({ "lastError": MISSING_RECEIVER }),
            )
        },
    )?;

    check(
        "a content script runs the whole battery against the worker",
        || {
            test.visit(1, &page)?;
            test.wait_for_report("content", "done", 1)?;
            let get = |key: &str| test.nth("content", key, 0);
            // What a content script has, and what it does not.
            let members = get("runtime-members")?;
            for present in [
                "id",
                "getURL",
                "getManifest",
                "sendMessage",
                "connect",
                "onMessage",
                "onConnect",
            ] {
                expect(
                    &members[present],
                    &json!(if present == "id" {
                        "string"
                    } else if present.starts_with("on") {
                        "object"
                    } else {
                        "function"
                    }),
                )?;
            }
            for absent in [
                "getContexts",
                "reload",
                "onInstalled",
                "onStartup",
                "onMessageExternal",
                "onConnectExternal",
                "connectNative",
                "sendNativeMessage",
            ] {
                expect(&members[absent], &json!("undefined"))?;
            }
            expect(
                get("unsupported-namespaces")?,
                json!({ "storage": "undefined", "scripting": "undefined", "permissions": "undefined" }),
            )?;
            let identity = get("identity")?;
            expect(&identity["idIsString"], &json!(true))?;
            expect(&identity["manifestName"], &json!("Elaris runtime demo"))?;
            expect(&identity["manifestVersion"], &json!("1.0"))?;
            expect(&identity["manifestIsACopy"], &json!(true))?;
            expect(
                &identity["url"],
                &json!(format!("chrome-extension://{demo}/a/b.html")),
            )?;
            expect(
                &identity["urlSlash"],
                &json!(format!("chrome-extension://{demo}/a/b.html")),
            )?;
            expect(
                &identity["urlEmpty"],
                &json!(format!("chrome-extension://{demo}/")),
            )?;
            expect(&identity["lastError"], &json!("undefined"))?;
            let invalid = get("invalid-calls")?;
            for call in [
                "sendMessageNoArgs",
                "sendMessageTooMany",
                "connectBadInfo",
                "getURLNumber",
            ] {
                let threw = invalid[call]["threw"].as_str().unwrap_or_default();
                if !threw.starts_with("TypeError: Error in invocation of runtime.") {
                    return Err(
                        format!("{call} did not throw as Chrome does: {}", invalid[call]).into(),
                    );
                }
            }
            // A listener that is not a function is ignored, as in Chrome.
            expect(&invalid["addListenerString"], &json!({}))?;
            expect(get("event-api")?, json!([true, true, false, false]))?;
            expect(get("contexts")?, json!("unavailable"))?;

            // One-off messages.
            expect(
                get("cb-echo")?,
                json!({ "response": { "echo": [1, "two", { "three": null }] }, "lastError": null }),
            )?;
            expect(
                get("promise-echo")?,
                json!({ "response": { "echo": "promise" } }),
            )?;
            expect(
                get("async-response")?,
                json!({ "response": { "late": true }, "lastError": null }),
            )?;
            expect(
                get("multi-listener")?,
                json!({ "response": { "from": "second-listener" }, "lastError": null }),
            )?;
            expect(
                get("listener-returns-nothing")?,
                json!({ "lastError": NO_RESPONSE }),
            )?;
            expect(
                get("listener-returns-promise")?,
                json!({ "response": { "promised": true }, "lastError": null }),
            )?;
            expect(
                get("second-response-ignored")?,
                json!({ "response": { "n": 1 }, "lastError": null }),
            )?;
            expect(
                get("listener-throws")?,
                json!({ "lastError": "listener failed" }),
            )?;
            let undefined = get("respond-undefined")?;
            expect(&undefined["lastError"], &Value::Null)?;
            // Messages that are not objects reach the listeners as they are; none of them answers a string or null.
            expect(get("string-message")?, json!({ "lastError": NO_RESPONSE }))?;
            expect(get("null-message")?, json!({ "lastError": NO_RESPONSE }))?;
            expect(get("rejected-promise")?, json!({}))?;
            expect(
                get("serialize-circular")?["threw"]
                    .as_str()
                    .map(|threw| threw.starts_with("TypeError")),
                Some(true),
            )?;
            expect(
                get("serialize-bigint")?["threw"]
                    .as_str()
                    .map(|threw| threw.starts_with("TypeError")),
                Some(true),
            )?;
            expect(
                get("serialize-odd-values")?["response"]["echo"].clone(),
                json!({ "d": "1970-01-01T00:00:00.000Z", "nan": null, "inf": null, "nested": [null] }),
            )?;
            expect(
                get("extension-id-explicit-own")?,
                json!({ "response": { "echo": "explicit" }, "lastError": null }),
            )?;
            expect(
                get("extension-id-foreign")?,
                json!({ "lastError": MISSING_RECEIVER }),
            )?;

            // What the worker saw of the sender: the browser's stamp, with no tab (there is no tabs API).
            let sender = get("sender-of-message")?["response"].clone();
            expect(
                &sender["keys"],
                &json!([
                    "documentId",
                    "documentLifecycle",
                    "frameId",
                    "id",
                    "origin",
                    "url"
                ]),
            )?;
            expect(&sender["id"], &json!(true))?;
            expect(&sender["origin"], &json!(server.origin()))?;
            expect(&sender["url"], &json!(page))?;
            expect(&sender["frameId"], &json!(0))?;
            expect(&sender["documentIdLength"], &json!(32))?;
            expect(&sender["documentLifecycle"], &json!("active"))?;
            expect(&sender["hasTab"], &json!(false))?;

            // Ports.
            let port = get("port-roundtrip")?;
            expect(&port["name"], &json!("probe-port"))?;
            expect(
                &port["messages"],
                &json!([{ "stage": "echo", "got": { "stage": "hello", "who": "content" } }]),
            )?;
            expect(&port["disconnectedByWorker"], &json!(true))?;
            expect(
                &port["postAfterDisconnect"]["threw"],
                &json!("Error: Attempting to use a disconnected port object"),
            )?;
            expect(
                get("port-client-disconnect")?,
                json!({ "name": "", "disconnectedLocally": true }),
            )?;
            let connect = test.nth("worker", "onConnect", 0)?;
            expect(&connect["name"], &json!("probe-port"))?;
            expect(&connect["senderId"], &json!(true))?;
            Ok(())
        },
    )?;

    check(
        "the content script is isolated from the page's own globals",
        || {
            let started = test.nth("content", "start", 0)?;
            expect(&started["pageGlobals"], &json!("undefined"))?;
            expect(&started["chromeRuntimeId"], &json!("string"))?;
            expect(&started["page"], &json!(page))
        },
    )?;

    check(
        "an extension page runs the same battery, with the rest of runtime",
        || {
            test.visit(2, &format!("chrome-extension://{demo}/page.html"))?;
            test.wait_for_report("page", "done", 1)?;
            let get = |key: &str| test.nth("page", key, 0);
            let members = get("runtime-members")?;
            for present in ["getContexts", "reload", "onInstalled", "onStartup"] {
                expect(
                    &members[present],
                    &json!(if present == "getContexts" || present == "reload" {
                        "function"
                    } else {
                        "object"
                    }),
                )?;
            }
            expect(&members["onMessageExternal"], &json!("undefined"))?;
            expect(
                get("cb-echo")?,
                json!({ "response": { "echo": [1, "two", { "three": null }] }, "lastError": null }),
            )?;
            let sender = get("sender-of-message")?["response"].clone();
            expect(
                &sender["origin"],
                &json!(format!("chrome-extension://{demo}")),
            )?;
            expect(
                &sender["url"],
                &json!(format!("chrome-extension://{demo}/page.html")),
            )?;
            expect(&sender["hasTab"], &json!(false))?;
            // Contexts: this page and the worker, named as Chrome names them.
            let contexts = get("contexts")?;
            let types: Vec<_> = contexts
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| c["type"].clone())
                .collect();
            expect(&json!(types), &json!(["BACKGROUND", "TAB"]))?;
            expect(
                get("port-roundtrip")?["disconnectedByWorker"].clone(),
                json!(true),
            )
        },
    )?;

    check(
        "another extension cannot send to, connect to or hear this one",
        || {
            test.wait_for_report("other", "to-other-extension", 1)?;
            test.wait_for_report("other", "port-to-other-extension", 1)?;
            expect(
                test.nth("other", "to-other-extension", 0)?,
                json!({ "response": null, "lastError": MISSING_RECEIVER }),
            )?;
            expect(
                test.nth("other", "port-to-other-extension", 0)?,
                json!({ "lastError": MISSING_RECEIVER }),
            )?;
            expect(test.all("worker", "heard-another-extension").len(), 0)?;
            // Neither extension's traffic reached the other, though both had listeners and were running.
            expect(test.all("other", "heard").len(), 0)?;
            expect(test.all("other", "heard-connection").len(), 0)?;
            let connections: Vec<_> = test
                .all("worker", "onConnect")
                .iter()
                .map(|c| c["name"].clone())
                .collect();
            if connections.contains(&json!("from-other")) {
                return Err("the demo's worker was connected to by the other extension".into());
            }
            Ok(())
        },
    )?;

    check(
        "an idle worker is ended, and a message wakes it with no lifecycle event",
        || {
            test.browser.set_extension_worker_limits(WorkerLimits {
                idle: Duration::from_millis(400),
                ..WorkerLimits::default()
            })?;
            test.wait_for_state(&demo_id, WorkerState::Stopped)?;
            let starts = test.all("worker", "worker-start").len();
            test.visit(1, &page)?;
            test.wait_for_report("content", "done", 2)?;
            expect(
                test.nth("content", "cb-echo", 1)?["response"]["echo"].clone(),
                json!([1, "two", { "three": null }]),
            )?;
            if test.all("worker", "worker-start").len() <= starts {
                return Err("the message did not start the worker again".into());
            }
            // The worker ran its script again; neither lifecycle event came with it.
            expect(test.all("worker", "onInstalled").len(), 1)?;
            expect(test.all("worker", "onStartup").len(), 0)?;
            Ok(test
                .browser
                .set_extension_worker_limits(WorkerLimits::default())?)
        },
    )?;

    check(
        "a browser start delivers onStartup to listeners that were saved, and no onInstalled",
        || {
            // What the next run of the browser would find: the registry as it was saved, at the same versions.
            let file = workspace.path().join("extensions.json");
            test.controller.borrow().registry().save(&file)?;
            let (restored, failures) = Registry::restore(&file)?;
            expect(failures.len(), 0)?;
            *test.controller.borrow_mut() = Controller::new(restored);
            let installed = test.all("other", "onInstalled").len();
            test.start(&other_id)?;
            test.wait_for_report("other", "onStartup", 1)?;
            expect(test.all("other", "onInstalled").len(), installed)
        },
    )?;

    check(
        "disabling stops the worker and the contexts, and a new page gets no script",
        || {
            let mut engine = LadybirdEngine {
                browser: &mut test.browser,
                views: &test.views,
            };
            test.controller
                .borrow_mut()
                .disable(&mut engine, &demo_id)?;
            test.wait_for_state(&demo_id, WorkerState::Stopped)?;
            let ran = test.all("content", "start").len();
            test.visit(1, &page)?;
            test.pump_for(Duration::from_millis(1500))?;
            expect(test.all("content", "start").len(), ran)?;
            // The other extension is untouched.
            if test.observed.borrow().states.get(&other_id.to_string())
                != Some(&WorkerState::Running)
            {
                return Err("disabling one extension stopped another".into());
            }
            Ok(())
        },
    )?;

    check(
        "enabling again starts a fresh worker, and removing forgets the extension",
        || {
            test.controller.borrow_mut().enable(&demo_id)?;
            test.start(&demo_id)?;
            test.wait_for_state(&demo_id, WorkerState::Running)?;
            let mut engine = LadybirdEngine {
                browser: &mut test.browser,
                views: &test.views,
            };
            test.controller
                .borrow_mut()
                .uninstall(&mut engine, &demo_id)?;
            test.wait_for_state(&demo_id, WorkerState::Stopped)?;
            let ran = test.all("content", "start").len();
            test.visit(1, &page)?;
            test.pump_for(Duration::from_millis(1000))?;
            expect(test.all("content", "start").len(), ran)
        },
    )?;

    export_reports(&test.reports)?;
    println!("extension runtime messaging: all checks passed");
    Ok(())
}

fn check(name: &str, run: impl FnOnce() -> Result) -> Result {
    run().map_err(|error| format!("FAILED: {name}: {error}"))?;
    println!("ok: {name}");
    Ok(())
}

fn expect<T: PartialEq + std::fmt::Debug>(got: T, want: T) -> Result {
    if got == want {
        Ok(())
    } else {
        Err(format!("expected {want:?}, got {got:?}").into())
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Serves the page and collects the reports, on loopback.
struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(reports: Reports) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => respond(stream, &reports),
                    Err(_) => thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        Ok(Self {
            port,
            stop,
            thread: Some(thread),
        })
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Records one `who=&key=&value=` report.
fn record(reports: &Reports, query: &str) {
    let Ok(url) = Url::parse(&format!("http://collector/?{query}")) else {
        return;
    };
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let value = query
        .get("value")
        .and_then(|text| serde_json::from_str(text).ok());
    reports.lock().unwrap().push(Report {
        who: query.get("who").cloned().unwrap_or_default(),
        key: query.get("key").cloned().unwrap_or_default(),
        value: value.unwrap_or(Value::Null),
    });
}

/// Writes the reports as sorted JSON lines in the shape the Chromium collector prints.
fn export_reports(reports: &Reports) -> Result<()> {
    let Some(path) = std::env::var_os(EXPORT_VARIABLE) else {
        return Ok(());
    };
    let mut lines: Vec<String> = reports
        .lock()
        .unwrap()
        .iter()
        .map(|report| {
            json!({ "who": report.who, "key": report.key, "value": report.value }).to_string()
        })
        .collect();
    lines.sort();
    std::fs::write(path, lines.join("\n") + "\n")?;
    Ok(())
}

fn respond(mut stream: TcpStream, reports: &Reports) {
    // The listener is non-blocking and the accepted stream may inherit that.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    // A read may end part way through the request line, so read until the line is complete, within a limit.
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(2).any(|pair| pair == b"\r\n") && request.len() < MAX_REQUEST_LINE {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(length) => request.extend_from_slice(&chunk[..length]),
        }
    }
    let complete = request.windows(2).any(|pair| pair == b"\r\n");
    let head = String::from_utf8_lossy(&request);
    let target = head.split_whitespace().nth(1).unwrap_or("/");
    if !complete {
        let _ = stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let (content_type, body) = match target.strip_prefix("/report") {
        Some(_) => {
            record(reports, target.trim_start_matches("/report?"));
            ("text/plain", "ok")
        }
        None => ("text/html", PAGE),
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}
