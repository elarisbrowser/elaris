//! Checks extension pages and package resources against real Ladybird views: `chrome-extension://`
//! pages load with their own origin and a secure context, run modules, stylesheets and images from
//! the package under the `extension_pages` policy, stay out of each other's reach, give websites
//! only what `web_accessible_resources` lists, and stop when the extension is disabled or removed.
//!
//! Run: `ladybird_extension_pages RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR`
//! where `EXTENSIONS_DIR` holds `page-demo` and `other-demo`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Event, Ladybird, WebView};
use elaris_extensions::{Controller, GrantPolicy};
use elaris_webext_manifest::ExtensionId;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A website that pokes at the extension named in its fragment, `#<id>` or `#<id>|<path to navigate to>`.
const WEBSITE: &str = r#"<!doctype html><title>website</title><body><script>
const [ext, navigate] = location.hash.slice(1).split("|");
const base = "chrome-extension://" + ext + "/";
const load = (element, url) => new Promise((resolve) => {
    element.onload = () => resolve("loaded");
    element.onerror = () => resolve("error");
    element.src = url;
    document.body.append(element);
});
(async () => {
    const report = { origin: location.origin };
    report.exposedImage = await load(new Image(), base + "public/exposed.png");
    report.privateImage = await load(new Image(), base + "private/secret.png");
    report.exposedScript = await load(document.createElement("script"), base + "public/exposed.js");
    report.privateScript = await load(document.createElement("script"), base + "private/script.js");
    try { report.fetch = (await fetch(base + "public/hello.txt")).status; }
    catch (error) { report.fetch = "blocked:" + error.name; }
    for (const path of ["private/page.html", "public/frame.html"]) {
        const frame = document.createElement("iframe");
        frame.src = base + path;
        document.body.append(frame);
    }
    window.open(base + "private/page.html");
    document.title = "WEB:" + JSON.stringify(report);
    if (navigate) setTimeout(() => { location.href = base + navigate; }, 100);
})();
</script>"#;

const EVIL_SCRIPT: &str = "document.title = 'EVIL RAN';";

#[derive(Default)]
struct Observed {
    title: String,
    titles: Vec<String>,
    loads_finished: u32,
    committed: Option<String>,
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extensions_dir = PathBuf::from(args.next().ok_or("missing extensions directory")?);
    std::fs::create_dir_all(&profile_dir)?;

    // The packages are copied, so the test can add a large asset, a file outside the package for
    // traversal to aim at, and a symlink out of it.
    let workspace = tempfile::tempdir()?;
    let page_dir = workspace.path().join("packages/page-demo");
    let other_dir = workspace.path().join("packages/other-demo");
    copy_dir(&extensions_dir.join("page-demo"), &page_dir)?;
    copy_dir(&extensions_dir.join("other-demo"), &other_dir)?;
    std::fs::write(page_dir.join("public/big.bin"), vec![7u8; 2 * 1024 * 1024])?;
    std::fs::write(
        workspace.path().join("packages/outside.txt"),
        "outside the package",
    )?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("../outside.txt", page_dir.join("link.txt"))?;

    let server = Server::start()?;
    let observed = Rc::new(RefCell::new(HashMap::<u64, Observed>::new()));
    let sink = Rc::clone(&observed);
    let mut browser = Ladybird::new(
        Some(&resource_dir),
        &profile_dir.canonicalize()?,
        move |view, event| {
            let mut all = sink.borrow_mut();
            let observed = all.entry(view).or_default();
            match event {
                Event::Title(title) => {
                    observed.titles.push(title.clone());
                    observed.title = title;
                }
                Event::Loading(false) => observed.loads_finished += 1,
                Event::NavigationCommitted(url) => observed.committed = Some(url),
                _ => {}
            }
        },
    )?;

    let controller = Rc::new(RefCell::new(Controller::default()));
    let page_id = controller
        .borrow_mut()
        .install_unpacked(&page_dir, GrantPolicy::Requested)?;
    let other_id = controller
        .borrow_mut()
        .install_unpacked(&other_dir, GrantPolicy::Requested)?;
    controller.borrow_mut().enable(&page_id)?;
    controller.borrow_mut().enable(&other_id)?;
    let provider = Rc::clone(&controller);
    browser.set_extension_resource_provider(move |ask| {
        provide_resource(provider.borrow().registry(), ask)
    })?;

    let mut views = HashMap::new();
    views.insert(1, browser.create_view(1, 60.0)?);
    views.insert(2, browser.create_view_in(2, 60.0, true)?);
    views.insert(3, browser.create_view(3, 60.0)?);
    for view in views.values_mut() {
        view.resize(800, 600, 1.0)?;
    }
    let mut test = Test {
        browser,
        views,
        observed,
        controller,
    };

    let page = format!("chrome-extension://{page_id}/page.html");
    let other_page = format!("chrome-extension://{other_id}/page.html");
    let website = server.url("/website");

    check(
        "an extension page runs with its own origin and the package's files",
        || {
            let url = format!(
                "{page}?remote={}&other={other_page}&probe=link.txt,..%2foutside.txt,%2e%2e/outside.txt,..\\outside.txt,missing.txt",
                server.url("/evil.js")
            );
            let report = test.visit_for_report(1, &url, "RESULT:")?;
            expect(&report, "origin", &format!("chrome-extension://{page_id}"))?;
            expect(&report, "secure", &true)?;
            expect(&report, "module", &"hello page")?;
            expect(&report, "color", &"rgb(1, 2, 3)")?;
            expect(&report, "logo", &true)?;
            expect(&report, "picture", &true)?;
            expect(
                &report,
                "sameExtensionFetch",
                &"hello from the exposed file\n",
            )?;
            expect(&report, "privateFetch", &200)?;
            expect(&report, "storage", &"stored")?;
            expect(&report, "bigBytes", &(2 * 1024 * 1024))
        },
    )?;
    check(
        "the extension_pages policy blocks inline script, eval and remote script",
        || {
            let url = format!("{page}?remote={}", server.url("/evil.js"));
            let report = test.visit_for_report(1, &url, "RESULT:")?;
            expect(&report, "inline", &false)?;
            expect(&report, "remoteScript", &"error")?;
            if !report["eval"]
                .as_str()
                .is_some_and(|eval| eval.starts_with("blocked:"))
            {
                return Err(format!("eval was not blocked: {}", report["eval"]).into());
            }
            test.pump_for(Duration::from_millis(800))?;
            if test.titles(1).iter().any(|title| title == "EVIL RAN") {
                return Err("a script from a website ran in an extension page".into());
            }
            Ok(())
        },
    )?;
    check("traversal and symlinks cannot leave the package", || {
        let url = format!(
            "{page}?probe=link.txt,..%2foutside.txt,%2e%2e/outside.txt,..\\outside.txt,missing.txt,public/hello.txt"
        );
        let report = test.visit_for_report(1, &url, "RESULT:")?;
        let probes = &report["probes"];
        for path in [
            "link.txt",
            "..%2foutside.txt",
            "%2e%2e/outside.txt",
            "..\\outside.txt",
            "missing.txt",
        ] {
            if probes[path] == 200 {
                return Err(format!("{path} was served").into());
            }
        }
        // The control: a file inside the package is served the same way.
        if probes["public/hello.txt"] != 200 {
            return Err(format!("the control file was not served: {report}").into());
        }
        Ok(())
    })?;
    check(
        "one extension page navigates to another page of its own",
        || {
            test.visit(1, &format!("{page}?go=1"))?;
            test.expect_title(1, |title| title == "SECOND:hello second:/second.html")
        },
    )?;
    check("extensions cannot reach each other", || {
        let own = format!("chrome-extension://{page_id}/public/hello.txt");
        test.visit(1, &format!("{other_page}?target={own}"))?;
        test.expect_title(1, |title| title.starts_with("OTHER:"))?;
        let report: Value = serde_json::from_str(&test.title(1)["OTHER:".len()..])?;
        expect(&report, "origin", &format!("chrome-extension://{other_id}"))?;
        let reach = report["reach"].as_str().unwrap_or_default();
        if !reach.starts_with("blocked:") {
            return Err(format!(
                "the other extension read this one's file: {}",
                report["reach"]
            )
            .into());
        }
        Ok(())
    })?;
    check("an extension page has a process of its own", || {
        test.visit_for_report(1, &page, "RESULT:")?;
        test.visit(3, &server.url("/"))?;
        let processes = test.browser.processes()?;
        let process_of = |view: u64| {
            processes
                .iter()
                .find(|process| process.tabs.iter().any(|tab| tab.view == view))
        };
        let extension = process_of(1).ok_or("no process hosts the extension page")?;
        let site = process_of(3).ok_or("no process hosts the website")?;
        if extension.pid == site.pid {
            return Err("an extension page shares a process with a website".into());
        }
        if extension.tabs.len() != 1 {
            return Err("the extension's process hosts something besides its page".into());
        }
        Ok(())
    })?;
    check(
        "a website reaches only the web-accessible resources",
        || {
            test.visit(3, &format!("{website}?run=1#{page_id}"))?;
            test.expect_title(3, |title| title.starts_with("WEB:"))?;
            let report: Value = serde_json::from_str(&test.title(3)["WEB:".len()..])?;
            expect(&report, "exposedImage", &"loaded")?;
            expect(&report, "exposedScript", &"loaded")?;
            expect(&report, "privateImage", &"error")?;
            expect(&report, "privateScript", &"error")?;
            if !report["fetch"]
                .as_str()
                .is_some_and(|fetch| fetch.starts_with("blocked:"))
            {
                return Err(format!(
                    "a website read an extension file with fetch: {}",
                    report["fetch"]
                )
                .into());
            }
            test.pump_for(Duration::from_millis(500))?;
            if test
                .titles(3)
                .iter()
                .any(|title| title == "PRIVATE SCRIPT RAN")
            {
                return Err("a private script ran in a website".into());
            }
            // A private page loaded in a frame or a window the website opened would be hosted somewhere.
            test.pump_for(Duration::from_secs(2))?;
            let processes = test.browser.processes()?;
            for process in &processes {
                let hosted = process
                    .frames
                    .iter()
                    .map(|frame| &frame.url)
                    .chain(process.tabs.iter().map(|tab| &tab.title));
                for url in hosted {
                    if url.contains("private/page.html") || url == "private page" {
                        return Err(
                            format!("a private page was loaded for a website: {url}").into()
                        );
                    }
                }
            }
            // The control, and the isolation of what was allowed: the exposed frame is in the extension's own process.
            let frame_host = processes
                .iter()
                .find(|process| {
                    process
                        .frames
                        .iter()
                        .any(|frame| frame.url.contains("public/frame.html"))
                })
                .ok_or("the exposed frame was not hosted by any process")?;
            if frame_host.site != page_id.to_string() {
                return Err(
                    format!("the exposed frame was hosted for {:?}", frame_host.site).into(),
                );
            }
            Ok(())
        },
    )?;
    check(
        "a website cannot navigate to a page that is not exposed",
        || {
            // The user opens the private page in this tab first (the control: the browser may), and the website that
            // follows must not be able to reuse that.
            test.visit(
                3,
                &format!("chrome-extension://{page_id}/private/page.html"),
            )?;
            test.expect_title(3, |title| title == "private page")?;
            test.visit(3, &format!("{website}?run=2#{page_id}|private/page.html"))?;
            test.expect_title(3, |title| title.starts_with("WEB:"))?;
            test.pump_for(Duration::from_secs(2))?;
            // The address bar shows the refused URL beside an error page, so the page's own title decides.
            if test.titles(3).iter().any(|title| title == "private page") {
                return Err(format!("the website reached {}", test.committed(3)).into());
            }
            Ok(())
        },
    )?;
    check(
        "a website can navigate to an exposed page, which gets its own process",
        || {
            test.visit(3, &format!("{website}?run=3#{page_id}|public/frame.html"))?;
            test.expect_title(3, |title| title.starts_with("WEB:"))?;
            test.expect_title(3, |title| title == "exposed frame")?;
            let processes = test.browser.processes()?;
            let hosts_website = processes.iter().any(|process| {
                process.tabs.iter().any(|tab| tab.view == 3) && process.site.contains("127.0.0.1")
            });
            if hosts_website {
                return Err("the exposed extension page stayed in the website's process".into());
            }
            Ok(())
        },
    )?;
    check(
        "a private window refuses an extension that has not been allowed there",
        || {
            test.views.get_mut(&2).ok_or("no view")?.load(&page)?;
            test.pump_for(Duration::from_secs(3))?;
            if test.title(2).starts_with("RESULT:") {
                return Err(
                    "an extension page loaded in a private window without permission".into(),
                );
            }
            // The control: once allowed, the same load works.
            {
                let mut engine = LadybirdEngine {
                    browser: &mut test.browser,
                    views: &test.views,
                };
                test.controller
                    .borrow_mut()
                    .set_private_browsing(&mut engine, &page_id, true)?;
            }
            test.visit_for_report(2, &page, "RESULT:")?;
            let mut engine = LadybirdEngine {
                browser: &mut test.browser,
                views: &test.views,
            };
            test.controller
                .borrow_mut()
                .set_private_browsing(&mut engine, &page_id, false)?;
            Ok(())
        },
    )?;
    check(
        "back, forward and reload return to an extension page that is still allowed",
        || {
            test.visit_for_report(1, &page, "RESULT:")?;
            test.visit(1, &server.url("/website"))?;
            test.traverse(1, -1)?;
            test.expect_title(1, page_ran)?;
            test.traverse(1, 1)?;
            test.expect_title(1, |title| title.starts_with("WEB:") || title == "website")?;
            test.traverse(1, -1)?;
            test.expect_title(1, page_ran)?;
            test.reload(1)?;
            test.expect_title(1, page_ran)
        },
    )?;
    check(
        "disabling stops an open extension page and the files it could still load",
        || {
            test.visit_for_report(1, &page, "RESULT:")?;
            test.expect_title(1, |title| title.starts_with("TICK:"))?;
            test.disable(&page_id)?;
            test.pump_for(Duration::from_millis(500))?;
            let settled = test.titles(1).len();
            test.pump_for(Duration::from_millis(1500))?;
            if test.titles(1)[settled..]
                .iter()
                .any(|title| title.starts_with("TICK:"))
            {
                return Err("the extension page kept running after it was disabled".into());
            }
            // Nothing of it loads any more, for the browser or for a website.
            test.views.get_mut(&1).ok_or("no view")?.load(&page)?;
            test.pump_for(Duration::from_secs(2))?;
            if test.title(1).starts_with("RESULT:") {
                return Err("a disabled extension's page loaded".into());
            }
            test.visit(3, &format!("{website}?run=4#{page_id}"))?;
            test.expect_title(3, |title| title.starts_with("WEB:"))?;
            let report: Value = serde_json::from_str(&test.title(3)["WEB:".len()..])?;
            expect(&report, "exposedImage", &"error")
        },
    )?;
    check(
        "a request still in flight when the extension is disabled never completes",
        || {
            test.controller.borrow_mut().enable(&page_id)?;
            // The control: while the extension is enabled, requests keep completing.
            test.visit_for_report(1, &format!("{page}?inflight=1"), "RESULT:")?;
            test.expect_title(1, |title| {
                title
                    .strip_prefix("INFLIGHT:")
                    .and_then(|count| count.parse::<u32>().ok())
                    .is_some_and(|count| count > 5)
            })?;
            test.disable(&page_id)?;
            test.pump_for(Duration::from_millis(500))?;
            let settled = test.titles(1).len();
            test.pump_for(Duration::from_secs(3))?;
            if test.titles(1)[settled..]
                .iter()
                .any(|title| title.starts_with("INFLIGHT:"))
            {
                return Err("a request completed after the extension was disabled".into());
            }
            Ok(())
        },
    )?;
    check(
        "enabling again serves it, and removing stops it for good",
        || {
            test.controller.borrow_mut().enable(&page_id)?;
            test.visit_for_report(1, &page, "RESULT:")?;
            test.expect_title(1, |title| title.starts_with("TICK:"))?;
            test.uninstall(&page_id)?;
            test.views.get_mut(&1).ok_or("no view")?.load(&page)?;
            test.pump_for(Duration::from_secs(2))?;
            if test.title(1).starts_with("RESULT:") {
                return Err("a removed extension's page loaded".into());
            }
            Ok(())
        },
    )?;

    println!("extension pages: all checks passed");
    Ok(())
}

/// Whether `title` is one the demo extension page sets, so the page itself is running.
fn page_ran(title: &str) -> bool {
    title.starts_with("RESULT:") || title.starts_with("TICK:")
}

fn check(name: &str, run: impl FnOnce() -> Result) -> Result {
    run().map_err(|error| format!("FAILED: {name}: {error}"))?;
    println!("ok: {name}");
    Ok(())
}

fn expect<T: serde::Serialize>(report: &Value, field: &str, expected: &T) -> Result {
    let expected = serde_json::to_value(expected)?;
    if report[field] == expected {
        Ok(())
    } else {
        Err(format!("{field} was {}, expected {expected}", report[field]).into())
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

struct Test {
    browser: Ladybird,
    views: HashMap<u64, WebView>,
    observed: Rc<RefCell<HashMap<u64, Observed>>>,
    controller: Rc<RefCell<Controller>>,
}

impl Test {
    fn title(&self, view: u64) -> String {
        self.observed
            .borrow()
            .get(&view)
            .map(|o| o.title.clone())
            .unwrap_or_default()
    }

    fn titles(&self, view: u64) -> Vec<String> {
        self.observed
            .borrow()
            .get(&view)
            .map(|o| o.titles.clone())
            .unwrap_or_default()
    }

    fn committed(&self, view: u64) -> String {
        self.observed
            .borrow()
            .get(&view)
            .and_then(|o| o.committed.clone())
            .unwrap_or_default()
    }

    fn pump_for(&mut self, duration: Duration) -> Result {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn wait_until(&mut self, limit: Duration, mut done: impl FnMut(&Self) -> bool) -> Result<bool> {
        let until = Instant::now() + limit;
        while !done(self) {
            if Instant::now() >= until {
                return Ok(false);
            }
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(true)
    }

    fn expect_title(&mut self, view: u64, matches: impl Fn(&str) -> bool) -> Result {
        if self.wait_until(Duration::from_secs(15), |test| matches(&test.title(view)))? {
            Ok(())
        } else {
            Err(format!(
                "unexpected title {:?}; committed {:?}; titles {:?}",
                self.title(view),
                self.committed(view),
                self.titles(view)
            )
            .into())
        }
    }

    /// Loads `url` and waits for the load to finish.
    fn visit(&mut self, view: u64, url: &str) -> Result {
        let before = self
            .observed
            .borrow()
            .get(&view)
            .map_or(0, |o| o.loads_finished);
        {
            let mut all = self.observed.borrow_mut();
            let observed = all.entry(view).or_default();
            observed.title.clear();
            observed.titles.clear();
        }
        self.views.get_mut(&view).ok_or("no such view")?.load(url)?;
        if self.wait_until(Duration::from_secs(30), |test| {
            test.observed
                .borrow()
                .get(&view)
                .map_or(0, |o| o.loads_finished)
                > before
        })? {
            Ok(())
        } else {
            Err(format!("{url} did not finish loading").into())
        }
    }

    /// Reloads the view and waits for the load to finish, so that nothing of it is still in flight when the next
    /// check starts: a load that finishes late would be taken for the next check's own.
    fn reload(&mut self, view: u64) -> Result {
        let before = self
            .observed
            .borrow()
            .get(&view)
            .map_or(0, |o| o.loads_finished);
        self.clear_titles(view);
        self.views.get_mut(&view).ok_or("no such view")?.reload()?;
        if self.wait_until(Duration::from_secs(30), |test| {
            test.observed
                .borrow()
                .get(&view)
                .map_or(0, |o| o.loads_finished)
                > before
        })? {
            Ok(())
        } else {
            Err("the reload did not finish loading".into())
        }
    }

    /// Loads `url` and returns the JSON an extension page reports in its title after `prefix`.
    fn visit_for_report(&mut self, view: u64, url: &str, prefix: &str) -> Result<Value> {
        self.visit(view, url)?;
        let seen = self.wait_until(Duration::from_secs(15), |test| {
            test.titles(view)
                .iter()
                .any(|title| title.starts_with(prefix))
        })?;
        if !seen {
            return Err(format!(
                "no report; title is {:?}, committed {:?}, titles {:?}",
                self.title(view),
                self.committed(view),
                self.titles(view)
            )
            .into());
        }
        let titles = self.titles(view);
        let report = titles
            .iter()
            .rev()
            .find_map(|title| title.strip_prefix(prefix))
            .ok_or("no report")?;
        Ok(serde_json::from_str(report)?)
    }

    /// Moves the view `delta` steps through its history and waits for the new document to report.
    fn traverse(&mut self, view: u64, delta: i32) -> Result {
        self.clear_titles(view);
        self.views
            .get_mut(&view)
            .ok_or("no such view")?
            .traverse_history(delta)?;
        Ok(())
    }

    fn clear_titles(&mut self, view: u64) {
        let mut all = self.observed.borrow_mut();
        let observed = all.entry(view).or_default();
        observed.title.clear();
        observed.titles.clear();
    }

    fn disable(&mut self, id: &ExtensionId) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.borrow_mut().disable(&mut engine, id)?;
        Ok(())
    }

    fn uninstall(&mut self, id: &ExtensionId) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.borrow_mut().uninstall(&mut engine, id)?;
        Ok(())
    }
}

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => respond(stream),
                    Err(_) => thread::sleep(Duration::from_millis(2)),
                }
            }
        });
        Ok(Self {
            port,
            stop,
            threads: vec![thread],
        })
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn respond(mut stream: TcpStream) {
    let mut request = [0; 2048];
    let length = stream.read(&mut request).unwrap_or(0);
    let request = String::from_utf8_lossy(&request[..length]);
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or(path);
    let (content_type, body) = match path {
        "/website" => ("text/html", WEBSITE),
        "/evil.js" => ("text/javascript", EVIL_SCRIPT),
        _ => ("text/html", "<!doctype html><title>plain</title>"),
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}
