//! Checks the extension runtime against a real Ladybird view: an unpacked Manifest V3 extension is
//! loaded, runs a content script in an isolated world on the page it was granted, stays out of
//! pages it was not granted and out of private windows, and stops when disabled or removed.
//!
//! Run: `ladybird_extensions RESOURCE_DIR PROFILE_DIR EXTENSION_DIR`

use elaris::ladybird::extensions::LadybirdEngine;
use elaris::ladybird::{Event, Ladybird, WebView};
use elaris_extensions::{Controller, DocumentContext, GrantPolicy};
use elaris_webext_manifest::{ExtensionId, RunAt};
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The page polls for what the extension leaves in the DOM and reports what it can see of the
/// extension's globals in its title, which is how this test observes the page.
const PAGE: &str = r#"<!doctype html><title>start</title><body><p id="target">page</p><script>
window.pageGlobal = "page";
setInterval(() => {
    const root = document.documentElement.dataset;
    if (root.extSaw !== undefined)
        document.title = "saw ext=" + typeof window.extSecret + " extsaw=" + root.extSaw +
            " text=" + document.getElementById("target").textContent + " tick=" + root.tick;
}, 25);
</script>"#;

const MARKED: &str = "saw ext=undefined extsaw=undefined text=changed by extension tick=";
const UNTOUCHED: &str = "start";

#[derive(Default)]
struct Observed {
    title: String,
    loads_finished: u32,
    committed: Option<String>,
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extension_dir = PathBuf::from(args.next().ok_or("missing extension directory")?);
    std::fs::create_dir_all(&profile_dir)?;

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
                Event::Title(title) => observed.title = title,
                Event::Loading(false) => observed.loads_finished += 1,
                Event::NavigationCommitted(url) => observed.committed = Some(url),
                _ => {}
            }
        },
    )?;
    let mut views = HashMap::new();
    views.insert(1, browser.create_view(1, 60.0)?);
    views.insert(2, browser.create_view_in(2, 60.0, true)?);
    for view in views.values_mut() {
        view.resize(800, 600, 1.0)?;
    }

    let mut controller = Controller::default();
    let id = controller.install_unpacked(&extension_dir, GrantPolicy::Requested)?;
    let mut test = Test {
        browser,
        views,
        observed,
        controller,
        id,
    };

    let granted = server.url("127.0.0.1", "/");
    let outside = server.url("localhost", "/");
    check(
        "an extension that is installed but not enabled does nothing",
        || {
            test.visit(1, &granted, false)?;
            test.expect_title_stays(1, UNTOUCHED)
        },
    )?;

    test.controller.enable(&test.id.clone())?;
    check("it marks a granted page from an isolated world", || {
        test.visit(1, &granted, false)?;
        test.expect_title_starts_with(1, MARKED)
    })?;
    check("it stays out of a page it was not granted", || {
        test.visit(1, &outside, false)?;
        test.expect_title_stays(1, UNTOUCHED)
    })?;
    check("it stays out of a private window", || {
        test.visit(2, &granted, true)?;
        test.expect_title_stays(2, UNTOUCHED)
    })?;

    check("disabling stops a script that is still running", || {
        test.visit(1, &granted, false)?;
        test.expect_title_starts_with(1, MARKED)?;
        test.disable()?;
        test.expect_title_frozen(1)
    })?;
    check("a disabled extension does not run on the next load", || {
        test.visit(1, &granted, false)?;
        test.expect_title_stays(1, UNTOUCHED)
    })?;

    check("enabling again works", || {
        test.controller.enable(&test.id.clone())?;
        test.visit(1, &granted, false)?;
        test.expect_title_starts_with(1, MARKED)
    })?;
    check("removing stops a script that is still running", || {
        test.uninstall()?;
        test.expect_title_frozen(1)
    })?;
    check("a removed extension does not run on the next load", || {
        test.visit(1, &granted, false)?;
        test.expect_title_stays(1, UNTOUCHED)
    })?;

    println!("extension runtime: all checks passed");
    Ok(())
}

fn check(name: &str, run: impl FnOnce() -> Result) -> Result {
    run().map_err(|error| format!("FAILED: {name}: {error}"))?;
    println!("ok: {name}");
    Ok(())
}

struct Test {
    browser: Ladybird,
    views: HashMap<u64, WebView>,
    observed: Rc<RefCell<HashMap<u64, Observed>>>,
    controller: Controller,
    id: ExtensionId,
}

impl Test {
    fn title(&self, view: u64) -> String {
        self.observed
            .borrow()
            .get(&view)
            .map(|o| o.title.clone())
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

    /// Loads `url`, then does what the browser does when a document finishes loading: asks the
    /// extension runtime what to run in it.
    fn visit(&mut self, view: u64, url: &str, private: bool) -> Result {
        let before = self
            .observed
            .borrow()
            .get(&view)
            .map_or(0, |o| o.loads_finished);
        self.observed
            .borrow_mut()
            .entry(view)
            .or_default()
            .title
            .clear();
        self.views.get_mut(&view).ok_or("no such view")?.load(url)?;
        let loaded = self.wait_until(Duration::from_secs(30), |test| {
            test.observed
                .borrow()
                .get(&view)
                .is_some_and(|o| o.loads_finished > before)
        })?;
        if !loaded {
            return Err(format!("{url} did not finish loading").into());
        }
        let committed = self.observed.borrow()[&view]
            .committed
            .clone()
            .unwrap_or_else(|| url.to_owned());
        let document = DocumentContext {
            url: Url::parse(&committed)?,
            is_private: private,
            is_top_frame: true,
        };
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        let skipped =
            self.controller
                .document_reached(&mut engine, view, &document, RunAt::DocumentIdle);
        if let Some(skipped) = skipped.first() {
            return Err(format!("{} could not run: {}", skipped.extension, skipped.error).into());
        }
        Ok(())
    }

    fn disable(&mut self) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.disable(&mut engine, &self.id.clone())?;
        Ok(())
    }

    fn uninstall(&mut self) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.uninstall(&mut engine, &self.id.clone())?;
        Ok(())
    }

    fn expect_title_starts_with(&mut self, view: u64, prefix: &str) -> Result {
        let seen = self.wait_until(Duration::from_secs(10), |test| {
            test.title(view).starts_with(prefix)
        })?;
        if seen {
            Ok(())
        } else {
            Err(format!(
                "title was {:?}, expected it to start with {prefix:?}",
                self.title(view)
            )
            .into())
        }
    }

    /// The page loaded and the extension left it alone: the title is the page's own, and stays so
    /// long enough for a script that was going to run to have done so.
    fn expect_title_stays(&mut self, view: u64, expected: &str) -> Result {
        let loaded =
            self.wait_until(Duration::from_secs(10), |test| test.title(view) == expected)?;
        if !loaded {
            return Err(format!("the page did not load; title is {:?}", self.title(view)).into());
        }
        self.pump_for(Duration::from_millis(1500))?;
        let title = self.title(view);
        if title == expected {
            Ok(())
        } else {
            Err(format!("title changed to {title:?}").into())
        }
    }

    /// Nothing changes the title any more: the script that was ticking has stopped.
    fn expect_title_frozen(&mut self, view: u64) -> Result {
        self.pump_for(Duration::from_millis(400))?;
        let frozen = self.title(view);
        self.pump_for(Duration::from_millis(1500))?;
        let now = self.title(view);
        if frozen == now {
            Ok(())
        } else {
            Err(format!("title kept changing: {frozen:?} -> {now:?}").into())
        }
    }
}

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Server {
    /// Serves the page on 127.0.0.1 and, where the host has IPv6, on ::1 at the same port, so
    /// `localhost` reaches it either way.
    fn start() -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let v4 = TcpListener::bind(("127.0.0.1", 0))?;
        let port = v4.local_addr()?.port();
        let mut listeners = vec![v4];
        if let Ok(v6) = TcpListener::bind(("::1", port)) {
            listeners.push(v6);
        }
        let threads = listeners
            .into_iter()
            .map(|listener| {
                listener
                    .set_nonblocking(true)
                    .expect("a listener can be made non-blocking");
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, _)) => respond(stream),
                            Err(_) => thread::sleep(Duration::from_millis(2)),
                        }
                    }
                })
            })
            .collect();
        Ok(Self {
            port,
            stop,
            threads,
        })
    }

    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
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
    let mut request = [0; 1024];
    let _ = stream.read(&mut request);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
        PAGE.len()
    );
    let _ = stream.write_all(response.as_bytes());
}
