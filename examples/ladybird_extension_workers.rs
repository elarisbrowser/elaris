//! Checks extension background service workers against the real engine: a module worker that imports from its
//! package runs as its extension's origin, takes the browser's lifecycle events, goes idle and is woken by an event,
//! cannot read another extension's files, and is killed, even in the middle of a script that never returns, when its
//! extension is disabled or removed.
//!
//! Run: `ladybird_extension_workers RESOURCE_DIR PROFILE_DIR EXTENSIONS_DIR`
//! where `EXTENSIONS_DIR` holds `worker-demo` and `worker-other-demo`.

use elaris::ladybird::extensions::{LadybirdEngine, provide_resource};
use elaris::ladybird::{
    Event, Ladybird, ProvidedResource, WebView, WorkerEventResult, WorkerLimits, WorkerState,
};
use elaris_extensions::{Controller, GrantPolicy};
use elaris_webext_manifest::ExtensionId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// What the browser process saw: the requests workers made to `/report`, with the origin it holds for each worker,
/// and every state change and answer the engine raised.
#[derive(Default)]
struct Observed {
    reports: Vec<(String, String)>,
    states: HashMap<String, Vec<WorkerState>>,
    answers: Vec<(String, u64, WorkerEventResult)>,
}

impl Observed {
    fn reported(&self, query: &str) -> Vec<&str> {
        self.reports
            .iter()
            .filter(|(_, url)| url.ends_with(&format!("/report?{query}")))
            .map(|(initiator, _)| initiator.as_str())
            .collect()
    }

    fn state(&self, extension: &str) -> Option<WorkerState> {
        self.states.get(extension)?.last().copied()
    }
}

struct Test {
    browser: Ladybird,
    // Workers have no views; the engine wants the set all the same.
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

    let workspace = tempfile::tempdir()?;
    let demo_dir = workspace.path().join("worker-demo");
    let other_dir = workspace.path().join("worker-other-demo");
    copy_dir(&extensions_dir.join("worker-demo"), &demo_dir)?;
    copy_dir(&extensions_dir.join("worker-other-demo"), &other_dir)?;

    let observed = Rc::new(RefCell::new(Observed::default()));
    let sink = Rc::clone(&observed);
    let browser = Ladybird::new(
        Some(&resource_dir),
        &profile_dir.canonicalize()?,
        move |_, event| match event {
            Event::ExtensionWorker {
                extension, state, ..
            } => sink
                .borrow_mut()
                .states
                .entry(extension)
                .or_default()
                .push(state),
            Event::ExtensionEvent {
                extension,
                event,
                result,
            } => sink.borrow_mut().answers.push((extension, event, result)),
            _ => {}
        },
    )?;
    let mut test = Test {
        browser,
        views: HashMap::new(),
        controller: Rc::new(RefCell::new(Controller::default())),
        observed,
    };

    let other_id = test
        .controller
        .borrow_mut()
        .install_unpacked(&other_dir, GrantPolicy::Requested)?;
    // The demo's worker tries to read the other extension's private file; it is told whose.
    std::fs::write(
        demo_dir.join("target.js"),
        format!("export const target = '{other_id}';\n"),
    )?;
    let demo_id = test
        .controller
        .borrow_mut()
        .install_unpacked(&demo_dir, GrantPolicy::Requested)?;
    test.controller.borrow_mut().enable(&demo_id)?;
    test.controller.borrow_mut().enable(&other_id)?;

    // The workers' own requests to `/report` are the test's way of seeing them; everything else is the registry's.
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

    let demo = demo_id.to_string();
    let other = other_id.to_string();
    let demo_origin = format!("chrome-extension://{demo}");
    let other_origin = format!("chrome-extension://{other}");

    check(
        "a module worker runs as its extension, in a service worker global scope, with its imports",
        || {
            test.start(&demo_id)?;
            test.start(&other_id)?;
            test.wait_for(|seen| {
                !seen
                    .reported("boot=ServiceWorkerGlobalScope%3Achrome-extension%3A%3Atrue")
                    .is_empty()
            })?;
            let seen = test.observed.borrow();
            let boot = seen.reported("boot=ServiceWorkerGlobalScope%3Achrome-extension%3A%3Atrue");
            if boot != [demo_origin.as_str()] {
                return Err(format!("the demo's worker was asked as {boot:?}").into());
            }
            Ok(())
        },
    )?;
    check("each worker is asked as its own extension", || {
        test.wait_for(|seen| !seen.reported("other=boot").is_empty())?;
        let seen = test.observed.borrow();
        if seen.reported("other=boot") != [other_origin.as_str()] {
            return Err("the other worker was not asked as its own extension".into());
        }
        Ok(())
    })?;
    check(
        "the install and activate events reach the worker and are answered",
        || {
            test.wait_for(|seen| {
                !seen.reported("event=install").is_empty()
                    && !seen.reported("event=activate").is_empty()
            })?;
            test.wait_for(|seen| {
                seen.answers
                    .iter()
                    .filter(|(extension, _, _)| extension == &demo)
                    .count()
                    >= 3
            })?;
            // One answer for each of the three events (install, activate, and `runtime.onInstalled` for the new
            // install), under distinct IDs, all dispatched.
            let seen = test.observed.borrow();
            let answers: Vec<_> = seen
                .answers
                .iter()
                .filter(|(extension, _, _)| extension == &demo)
                .collect();
            let mut ids: Vec<u64> = answers.iter().map(|(_, id, _)| *id).collect();
            ids.sort_unstable();
            ids.dedup();
            if answers.len() != 3
                || ids.len() != 3
                || answers
                    .iter()
                    .any(|(_, _, result)| *result != WorkerEventResult::Dispatched)
            {
                return Err(
                    format!("expected three distinct dispatched answers, got {answers:?}").into(),
                );
            }
            Ok(())
        },
    )?;
    check("a worker cannot read another extension's files", || {
        test.wait_for(|seen| {
            !seen.reported("peek=blocked").is_empty() || !seen.reported("peek=read").is_empty()
        })?;
        let seen = test.observed.borrow();
        if !seen.reported("peek=read").is_empty() {
            return Err("a worker read another extension's private file".into());
        }
        if seen.reported("peek=blocked") != [demo_origin.as_str()] {
            return Err("the refusal did not come to the demo's worker".into());
        }
        Ok(())
    })?;
    check(
        "disabling ends a worker that is stuck in a script, and nothing starts it again",
        || {
            test.wait_for(|seen| !seen.reported("other=busy").is_empty())?;
            // The request is not the proof that the loop has begun. A worker that takes and answers events is not in
            // it; one that leaves an event unanswered while time passes is.
            let mut blocked = false;
            for _ in 0..20 {
                let event = test.browser.extension_event(&other, 1)?;
                test.pump_for(Duration::from_millis(400))?;
                let answered = test
                    .observed
                    .borrow()
                    .answers
                    .iter()
                    .any(|(_, id, _)| *id == event);
                if !answered {
                    blocked = true;
                    break;
                }
            }
            if !blocked {
                return Err(
                    "the worker never stopped answering events, so it was not blocked".into(),
                );
            }
            test.disable(&other_id)?;
            test.wait_for(|seen| seen.state(&other) == Some(WorkerState::Stopped))?;
            if test.browser.extension_event(&other, 1).is_ok() {
                return Err("an event was sent to a disabled extension's worker".into());
            }
            test.start(&other_id)?;
            test.pump_for(Duration::from_millis(500))?;
            if test.observed.borrow().state(&other) != Some(WorkerState::Stopped) {
                return Err("a disabled extension's worker was started".into());
            }
            Ok(())
        },
    )?;
    check("an idle worker ends, and an event wakes it again", || {
        // Held, a worker is not idle: the hold is what an asynchronous extension API call will take.
        let hold = test.browser.extension_worker_hold(&demo)?;
        test.browser.set_extension_worker_limits(WorkerLimits {
            idle: Duration::from_millis(500),
            ..WorkerLimits::default()
        })?;
        test.pump_for(Duration::from_millis(1500))?;
        if test.observed.borrow().state(&demo) != Some(WorkerState::Running) {
            return Err("a held worker went idle".into());
        }
        test.browser.extension_worker_release(&demo, hold)?;
        test.wait_for(|seen| seen.state(&demo) == Some(WorkerState::Stopped))?;
        let activations = test.observed.borrow().reported("event=activate").len();
        let event = test.browser.extension_event(&demo, 1)?;
        test.wait_for(|seen| {
            seen.answers
                .iter()
                .any(|(_, id, result)| *id == event && *result == WorkerEventResult::Dispatched)
        })?;
        test.wait_for(|seen| seen.reported("event=activate").len() > activations)
    })?;
    check(
        "removing an extension ends its worker and forgets it",
        || {
            test.browser
                .set_extension_worker_limits(WorkerLimits::default())?;
            test.wait_for(|seen| seen.state(&demo) == Some(WorkerState::Running))?;
            test.uninstall(&demo_id)?;
            test.wait_for(|seen| seen.state(&demo) == Some(WorkerState::Stopped))?;
            if test.browser.extension_event(&demo, 0).is_ok() {
                return Err("an event was sent to a removed extension's worker".into());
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
