//! Runs the storage probe (`tools/extension-compat/storage-probe`) in the real engine against the real store, and
//! compares what its worker saw with what Chromium did (`chromium-159.json`, from `storage_probe.py`).
//!
//! The probe's worker reports one JSON object. Everything that differs from Chromium must be listed in `KNOWN_DIFFERENCES`
//! with why, so a new difference is a failure and a fixed one is too.
//!
//! Run: `ladybird_extension_storage RESOURCE_DIR PROFILE_DIR PROBE_DIR`, `PROBE_DIR` being `storage-probe`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{Ladybird, ProvidedResource};
use elaris_extensions::{Controller, GrantPolicy, Storage};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// How long the probe may take: it waits on 100 ms settles and 10 MiB writes.
const PROBE_TIMEOUT: Duration = Duration::from_secs(180);

/// Where the probe sends its results.
const SEND_LINE: &str = "const send = (text) => fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: text });";

/// What differs from Chromium: the probe result's name, exactly what Elaris must report for it, and why. Anything else
/// under the same name is a failure.
const KNOWN_DIFFERENCES: &[(&str, &str, &str)] = &[
    (
        "surface",
        r#"{"QUOTA_BYTES":10485760,"local":["QUOTA_BYTES","clear","get","getBytesInUse","getKeys","onChanged","remove","set","setAccessLevel"],"managed":"undefined","session":["QUOTA_BYTES","clear","get","getBytesInUse","getKeys","onChanged","remove","set","setAccessLevel"],"sessionQuota":10485760,"storage":["AccessLevel","local","onChanged","session"],"sync":"undefined"}"#,
        "`sync` and `managed` are not provided: there is no account to sync with and no policy to manage",
    ),
    (
        "session:bytes",
        r#"{"ok":2}"#,
        "Chromium estimates a session area's memory; Elaris counts key and JSON bytes, as for `local`",
    ),
    (
        "session:bytes100",
        r#"{"ok":107}"#,
        "as `session:bytes`: Chromium reports 112 for a 100-byte string, Elaris 107",
    ),
];

fn main() -> Result {
    let mut args = env::args_os().skip(1);
    let resource_dir = PathBuf::from(args.next().ok_or("missing Ladybird resource directory")?);
    let profile_dir = PathBuf::from(args.next().ok_or("missing profile directory")?);
    let probe_dir = PathBuf::from(args.next().ok_or("missing probe directory")?);
    std::fs::create_dir_all(&profile_dir)?;

    let workspace = tempfile::tempdir()?;
    let extension_dir = workspace.path().join("storage-probe");
    std::fs::create_dir_all(&extension_dir)?;
    std::fs::copy(
        probe_dir.join("manifest.json"),
        extension_dir.join("manifest.json"),
    )?;

    let mut browser = Ladybird::new(Some(&resource_dir), &profile_dir.canonicalize()?, |_, _| {})?;
    let storage = Storage::new(workspace.path().join("storage"));
    let controller = Rc::new(RefCell::new(
        Controller::default().with_storage(storage.clone()),
    ));
    let id = controller
        .borrow_mut()
        .install_unpacked(&extension_dir, GrantPolicy::Requested)?;

    // The worker reports through its own package, which the provider records: an extension's process makes no network
    // requests in this build, and the report is the one thing that has to leave it.
    let worker = std::fs::read_to_string(probe_dir.join("worker.js"))?;
    assert!(worker.contains(SEND_LINE), "the probe's send line changed");
    std::fs::write(
        extension_dir.join("worker.js"),
        worker.replace(
            SEND_LINE,
            &format!(
                "const send = (text) => fetch('chrome-extension://{id}/report?' + encodeURIComponent(text));"
            ),
        ),
    )?;
    let report: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = Arc::clone(&report);
    let served = Rc::clone(&controller);
    browser.set_extension_resource_provider(move |ask| {
        if let Some((_, query)) = ask.url.split_once("/report?") {
            let text = url::form_urlencoded::parse(format!("x={query}").as_bytes())
                .next()
                .map(|(_, text)| text.into_owned());
            *sink.lock().unwrap() = text;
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
    let until = Instant::now() + PROBE_TIMEOUT;
    let text = loop {
        browser.pump()?;
        if let Some(text) = report.lock().unwrap().clone() {
            break text;
        }
        if Instant::now() >= until {
            return Err("timed out waiting for the probe's report".into());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let got: Value = serde_json::from_str(&text)?;
    if let Ok(path) = env::var("ELARIS_STORAGE_REPORT") {
        std::fs::write(path, serde_json::to_string_pretty(&got)?)?;
    }
    if let Some(crash) = got.get("crashed") {
        return Err(format!("the probe crashed: {crash}").into());
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(
        probe_dir.join("chromium-159.json"),
    )?)?;
    compare(&got, &want)
}

fn compare(got: &Value, want: &Value) -> Result {
    let (got, want) = (got.as_object().unwrap(), want.as_object().unwrap());
    let known: BTreeMap<_, _> = KNOWN_DIFFERENCES
        .iter()
        .map(|(name, expected, why)| (*name, (*expected, *why)))
        .collect();
    let names: BTreeSet<_> = got.keys().chain(want.keys()).collect();
    let mut unexpected = Vec::new();
    let mut matched = 0;
    for name in names {
        let same = got.get(name) == want.get(name);
        match (same, known.get(name.as_str())) {
            (true, None) => matched += 1,
            (true, Some((_, why))) => {
                unexpected.push(format!("{name}: now matches Chromium ({why})"))
            }
            (false, Some((expected, why))) => {
                let expected: Value = serde_json::from_str(expected)?;
                if got.get(name) != Some(&expected) {
                    unexpected.push(format!(
                        "{name}: expected {expected} ({why}), got {}",
                        got.get(name).unwrap_or(&Value::Null)
                    ));
                }
            }
            (false, None) => unexpected.push(format!(
                "{name}:\n    elaris   {}\n    chromium {}",
                got.get(name).unwrap_or(&Value::Null),
                want.get(name).unwrap_or(&Value::Null)
            )),
        }
    }
    println!(
        "{matched} results match Chromium, {} differ as documented",
        known.len()
    );
    if unexpected.is_empty() {
        Ok(())
    } else {
        Err(format!("unexpected differences:\n  {}", unexpected.join("\n  ")).into())
    }
}
