//! Loads an unpacked extension into the real engine and says how far it gets: what the registry made of its manifest,
//! what its worker did, and every `chrome.storage` call it made. For finding what a real extension needs that Elaris
//! does not have yet; nothing here asserts.
//!
//! Run: `ladybird_extension_load RESOURCE_DIR PROFILE_DIR EXTENSION_DIR [SECONDS]`

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Event, Ladybird, ProvidedResource};
use elaris_extensions::{Controller, GrantPolicy, Storage};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let extension_dir = PathBuf::from(args.next().ok_or("missing extension directory")?);
    let seconds: u64 = args
        .next()
        .and_then(|text| text.to_str().and_then(|text| text.parse().ok()))
        .unwrap_or(20);
    std::fs::create_dir_all(&profile_dir)?;

    let workspace = tempfile::tempdir()?;
    let storage = Storage::new(workspace.path().join("storage"));
    let controller = Rc::new(RefCell::new(
        Controller::default().with_storage(storage.clone()),
    ));
    let id = match controller
        .borrow_mut()
        .install_unpacked(&extension_dir, GrantPolicy::Requested)
    {
        Ok(id) => id,
        Err(error) => {
            println!("install: refused: {error}");
            return Ok(());
        }
    };
    println!("install: ok, id {id}");
    {
        let controller = controller.borrow();
        let extension = controller.registry().get(&id).ok_or("not installed")?;
        println!("  granted: {:?}", extension.grants());
    }

    let started = Instant::now();
    let mut browser = Ladybird::new(
        Some(&resource_dir),
        &profile_dir.canonicalize()?,
        move |_, event| {
            if let Event::ExtensionWorker { state, .. } = event {
                println!(
                    "[{:>5.1}s] worker {state:?}",
                    started.elapsed().as_secs_f32()
                );
            }
        },
    )?;
    let served = Rc::clone(&controller);
    // A survey shim in the extension may report each `chrome.*` member Elaris lacks as a request for
    // `/__missing/<name>`; those are collected here and not served from the package.
    let missing = Rc::new(RefCell::new(Vec::<String>::new()));
    let misses = Rc::clone(&missing);
    browser.set_extension_resource_provider(move |ask| {
        if let Some((_, name)) = ask.url.split_once("/__missing/") {
            let name = url::form_urlencoded::parse(format!("x={name}").as_bytes())
                .next()
                .map(|(_, name)| name.into_owned())
                .unwrap_or_default();
            misses.borrow_mut().push(name);
            return Some(ProvidedResource {
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: Vec::new(),
            });
        }
        provide_resource(served.borrow().registry(), ask)
    })?;
    let answering = storage.clone();
    browser.set_extension_storage_handler(move |extension, request| {
        let answer = answering.handle_json(extension, request);
        let call: Value = serde_json::from_str(request).unwrap_or_default();
        let outcome: Value = serde_json::from_str(&answer).unwrap_or_default();
        println!(
            "[{:>5.1}s] storage.{}.{} {} -> {}",
            started.elapsed().as_secs_f32(),
            call["area"].as_str().unwrap_or("?"),
            call["op"].as_str().unwrap_or("?"),
            call["keys"]
                .as_array()
                .map(|keys| format!("{} keys", keys.len()))
                .unwrap_or_else(|| call["items"]
                    .as_object()
                    .map(|items| format!("{} items", items.len()))
                    .unwrap_or_default()),
            if outcome.get("error").is_some() {
                format!("error {}", outcome["error"])
            } else {
                "ok".to_owned()
            }
        );
        Some(answer)
    })?;

    controller.borrow_mut().enable(&id)?;
    let views = HashMap::new();
    if let Err(error) = controller.borrow().start_background(
        &mut LadybirdEngine {
            browser: &mut browser,
            views: &views,
        },
        &id,
    ) {
        println!("start: refused: {error}");
        return Ok(());
    }
    let until = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < until {
        browser.pump()?;
        thread::sleep(Duration::from_millis(5));
    }
    let mut missing = missing.borrow().clone();
    missing.sort();
    missing.dedup();
    println!("chrome.* members the extension reached for that Elaris does not provide:");
    for name in missing {
        println!("  {name}");
    }
    Ok(())
}
