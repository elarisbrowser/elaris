//! Checks extension network access against the real engine: a worker may read a host its extension was granted even
//! though the host sends no CORS headers, an extension that was granted nothing is held to CORS, and a request in
//! flight is cancelled when its extension is removed.
//!
//! Run: `ladybird_extension_network RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR`
//! where `EXTENSIONS_DIR` holds `network-demo`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Event, Ladybird, ProvidedResource, WebView};
use elaris_extensions::{Controller, GrantPolicy};
use elaris_webext_manifest::ExtensionId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const SECRET: &str = "granted-only";

/// What the local server saw. It sends no CORS headers.
#[derive(Default)]
struct Server {
    hanging: AtomicUsize,
    abandoned: AtomicUsize,
}

fn serve(server: &Arc<Server>) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = Arc::clone(server);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            thread::spawn(move || respond(stream, &server));
        }
    });
    Ok(port)
}

fn respond(mut stream: TcpStream, server: &Server) {
    // The whole request head first: a header that arrives late is not the client going away.
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    if request.starts_with("GET /hang") {
        server.hanging.fetch_add(1, Ordering::SeqCst);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        // Nothing more is sent on a request; only the connection closing (or failing) is the client having gone.
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        server.abandoned.fetch_add(1, Ordering::SeqCst);
        return;
    }
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SECRET}",
        SECRET.len()
    );
}

/// What the browser process saw: the reports workers made, and with which origin.
#[derive(Default)]
struct Observed {
    reports: Vec<(String, String)>,
}

impl Observed {
    fn reported(&self, query: &str) -> Vec<&str> {
        self.reports
            .iter()
            .filter(|(_, url)| url.ends_with(&format!("/report?{query}")))
            .map(|(initiator, _)| initiator.as_str())
            .collect()
    }
}

struct Test {
    browser: Ladybird,
    views: HashMap<u64, WebView>,
    controller: Rc<RefCell<Controller>>,
    observed: Rc<RefCell<Observed>>,
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extensions_dir = PathBuf::from(args.next().ok_or("missing extensions directory")?);
    std::fs::create_dir_all(&profile_dir)?;

    let server = Arc::new(Server::default());
    let port = serve(&server)?;
    let workspace = tempfile::tempdir()?;
    let mut ids = Vec::new();
    for (name, policy) in [
        ("granted", GrantPolicy::Requested),
        ("ungranted", GrantPolicy::Nothing),
    ] {
        let dir = workspace.path().join(name);
        copy_dir(&extensions_dir.join("network-demo"), &dir)?;
        std::fs::write(
            dir.join("target.js"),
            format!(
                "self.serverUrl = 'http://127.0.0.1:{port}';\nself.hang = {};\n",
                name == "granted"
            ),
        )?;
        // The manifests differ only by name, so that the two get distinct identities.
        let manifest = std::fs::read_to_string(dir.join("manifest.json"))?
            .replace("network demo", &format!("network demo ({name})"));
        std::fs::write(dir.join("manifest.json"), manifest)?;
        ids.push((name, dir, policy));
    }

    let observed = Rc::new(RefCell::new(Observed::default()));
    let browser = Ladybird::new(
        Some(&resource_dir),
        &profile_dir.canonicalize()?,
        |_, _: Event| {},
    )?;
    let mut test = Test {
        browser,
        views: HashMap::new(),
        controller: Rc::new(RefCell::new(Controller::default())),
        observed,
    };
    let mut installed = HashMap::new();
    for (name, dir, policy) in ids {
        let id = test
            .controller
            .borrow_mut()
            .install_unpacked(&dir, policy)?;
        test.controller.borrow_mut().enable(&id)?;
        installed.insert(name, id);
    }

    let reports = Rc::clone(&test.observed);
    let controller = Rc::clone(&test.controller);
    test.browser.set_extension_resource_provider(move |ask| {
        if ask.url.contains("/report?") {
            reports
                .borrow_mut()
                .reports
                .push((ask.initiator.clone().unwrap_or_default(), ask.url.clone()));
            return Some(ProvidedResource {
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"ok".to_vec(),
            });
        }
        provide_resource(controller.borrow().registry(), ask)
    })?;

    let granted = installed["granted"].clone();
    let ungranted = installed["ungranted"].clone();
    let origin = |id: &ExtensionId| format!("chrome-extension://{id}");

    check(
        "a worker reads a host its extension was granted, which sends no CORS headers",
        || {
            test.start(&granted)?;
            let query = format!("data={SECRET}");
            test.wait_for(|seen| !seen.reported(&query).is_empty())?;
            if test.observed.borrow().reported(&query) != [origin(&granted).as_str()] {
                return Err("the read did not come from the granted extension".into());
            }
            Ok(())
        },
    )?;
    check(
        "an extension that was granted nothing is held to CORS",
        || {
            test.start(&ungranted)?;
            test.wait_for(|seen| !seen.reported("data=blocked").is_empty())?;
            let seen = test.observed.borrow();
            if seen.reported("data=blocked") != [origin(&ungranted).as_str()]
                || seen.reported(&format!("data={SECRET}")).len() != 1
            {
                return Err(
                    "the ungranted extension was not refused, or the granted one was".into(),
                );
            }
            Ok(())
        },
    )?;
    check(
        "removing an extension cancels the request it has in flight",
        || {
            let until = Instant::now() + Duration::from_secs(20);
            while server.hanging.load(Ordering::SeqCst) == 0 {
                if Instant::now() >= until {
                    return Err("the worker never made the request".into());
                }
                test.pump_for(Duration::from_millis(20))?;
            }
            test.uninstall(&granted)?;
            while server.abandoned.load(Ordering::SeqCst) == 0 {
                if Instant::now() >= until {
                    return Err("the request outlived its extension".into());
                }
                test.pump_for(Duration::from_millis(20))?;
            }
            Ok(())
        },
    )?;
    Ok(())
}

impl Test {
    fn start(&mut self, id: &ExtensionId) -> Result {
        let mut engine = LadybirdEngine {
            browser: &mut self.browser,
            views: &self.views,
        };
        self.controller.borrow().start_background(&mut engine, id)?;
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

    fn pump_for(&mut self, duration: Duration) -> Result {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn wait_for(&mut self, done: impl Fn(&Observed) -> bool) -> Result {
        let until = Instant::now() + Duration::from_secs(20);
        while !done(&self.observed.borrow()) {
            if Instant::now() >= until {
                return Err("timed out waiting for the engine".into());
            }
            self.browser.pump()?;
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

fn check(name: &str, run: impl FnOnce() -> Result) -> Result {
    run().map_err(|error| format!("FAILED: {name}: {error}"))?;
    println!("ok: {name}");
    Ok(())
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
