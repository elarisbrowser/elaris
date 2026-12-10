//! Runs `combined-demo`, a worker that uses `chrome.runtime`, `chrome.storage` and a granted network host together,
//! in the real engine against the real store and a deterministic local server, and checks what it reported.
//!
//! The server sends no CORS headers, so the granted read can only succeed through the extension's host grant, and
//! the same server under the name `localhost` (not granted) must be refused even though the request reaches it.
//!
//! Run: `ladybird_extension_combined RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR` where `EXTENSIONS_DIR` holds
//! `combined-demo`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Ladybird, ProvidedResource};
use elaris_extensions::{Controller, GrantPolicy, Storage};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const BODY: &str = "synthetic-vault-data";
const TIMEOUT: Duration = Duration::from_secs(60);

/// The `Host` header of every request the server answered.
type Hosts = Arc<Mutex<Vec<String>>>;

fn serve(hosts: &Hosts) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let hosts = Arc::clone(hosts);
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let hosts = Arc::clone(&hosts);
            thread::spawn(move || {
                let mut head = Vec::new();
                let mut chunk = [0u8; 2048];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(read) => head.extend_from_slice(&chunk[..read]),
                    }
                }
                let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                if let Some(host) = head
                    .lines()
                    .find_map(|line| line.strip_prefix("host: "))
                    .map(|host| host.split(':').next().unwrap_or("").to_owned())
                {
                    hosts.lock().unwrap().push(host);
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
                    BODY.len()
                );
            });
        }
    });
    Ok(port)
}

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extensions_dir = PathBuf::from(args.next().ok_or("missing extensions directory")?);
    std::fs::create_dir_all(&profile_dir)?;

    let hosts = Hosts::default();
    let port = serve(&hosts)?;
    let workspace = tempfile::tempdir()?;
    let extension_dir = workspace.path().join("combined-demo");
    copy_dir(&extensions_dir.join("combined-demo"), &extension_dir)?;
    std::fs::write(
        extension_dir.join("config.js"),
        format!(
            "export const SERVER = 'http://127.0.0.1:{port}';\nexport const UNGRANTED_SERVER = 'http://localhost:{port}';\n"
        ),
    )?;

    let mut browser = Ladybird::new(Some(&resource_dir), &profile_dir.canonicalize()?, |_, _| {})?;
    let storage = Storage::new(workspace.path().join("storage"));
    let controller = Rc::new(RefCell::new(
        Controller::default().with_storage(storage.clone()),
    ));
    let id = controller
        .borrow_mut()
        .install_unpacked(&extension_dir, GrantPolicy::Requested)?;

    let report: Rc<RefCell<Option<String>>> = Rc::default();
    let sink = Rc::clone(&report);
    let served = Rc::clone(&controller);
    browser.set_extension_resource_provider(move |ask| {
        if let Some((_, query)) = ask.url.split_once("/report?") {
            let text = url::form_urlencoded::parse(format!("x={query}").as_bytes())
                .next()
                .map(|(_, text)| text.into_owned());
            *sink.borrow_mut() = text;
            return Some(ProvidedResource {
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: b"ok".to_vec(),
            });
        }
        provide_resource(served.borrow().registry(), ask)
    })?;
    let answering = storage.clone();
    browser.set_extension_storage_handler(move |extension, request| {
        Some(answering.handle_json(extension, request))
    })?;

    controller.borrow_mut().enable(&id)?;
    let views = HashMap::new();
    controller.borrow().start_background(
        &mut LadybirdEngine {
            browser: &mut browser,
            views: &views,
        },
        &id,
    )?;
    let until = Instant::now() + TIMEOUT;
    let text = loop {
        browser.pump()?;
        if let Some(text) = report.borrow().clone() {
            break text;
        }
        if Instant::now() >= until {
            return Err("timed out waiting for the worker's report".into());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let got: Value = serde_json::from_str(&text)?;
    let seen = hosts.lock().unwrap().clone();

    let want = json!({
        "runtime": { "idMatchesUrl": true, "name": "Elaris combined demo", "version": "1.0" },
        "storage": {
            "local": { "greeting": "hello", "counter": 1 },
            "session": { "scratch": { "n": 2 } },
            "changes": [
                { "area": "local", "keys": ["counter", "greeting"] },
                { "area": "session", "keys": ["scratch"] }
            ]
        },
        "network": { "granted": { "ok": BODY } }
    });
    check("runtime", &got["runtime"], &want["runtime"])?;
    for key in ["local", "session"] {
        check(
            &format!("storage.{key}"),
            &got["storage"][key],
            &want["storage"][key],
        )?;
    }
    // Key order within one change event is not part of the contract.
    let mut changes = got["storage"]["changes"].clone();
    for change in changes.as_array_mut().into_iter().flatten() {
        if let Some(keys) = change["keys"].as_array_mut() {
            keys.sort_by_key(|key| key.as_str().unwrap_or("").to_owned());
        }
    }
    check("storage.changes", &changes, &want["storage"]["changes"])?;
    if got["storage"]["bytes"].as_u64().unwrap_or(0) == 0 {
        return Err("storage.local.getBytesInUse reported nothing for stored data".into());
    }
    check(
        "network.granted",
        &got["network"]["granted"],
        &want["network"]["granted"],
    )?;
    if got["network"]["ungranted"]["error"].is_null() {
        return Err(format!(
            "the ungranted host was readable: {}",
            got["network"]["ungranted"]
        )
        .into());
    }
    println!(
        "ok: network.ungranted refused ({})",
        got["network"]["ungranted"]["error"]
    );
    if !seen.iter().any(|host| host == "localhost") {
        return Err(
            "the ungranted request never reached the server, so CORS was not what refused it"
                .into(),
        );
    }
    println!("ok: the ungranted request reached the server and the response was withheld");
    Ok(())
}

fn check(name: &str, got: &Value, want: &Value) -> Result {
    if got != want {
        return Err(format!("FAILED: {name}\n  got  {got}\n  want {want}").into());
    }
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
