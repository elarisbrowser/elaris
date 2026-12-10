// SPDX-License-Identifier: GPL-3.0-only

//! Connects the registry to an engine.
//!
//! [`Engine`] is everything the runtime needs from a web engine, so the same lifecycle logic drives
//! Ladybird in the browser and a recording fake in tests. The controller is the one place that turns
//! a lifecycle change into engine calls, which keeps enable, disable and removal from forgetting to
//! tell the engine. It borrows the engine for each call because the engine's views belong to the
//! browser, not to the extension runtime.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use url::Url;

use elaris_webext_manifest::{ApiPermission, ExtensionId, ResourcePath, RunAt, WorkerKind};

use crate::browser::{BrowserApi, BrowserEvent, BrowserHost};
use crate::error::ExtensionError;
use crate::grants::GrantPolicy;
use crate::injection::{self, DocumentContext, Injection, Skipped};
use crate::registry::{Extension, Generation, Registry};
use crate::storage::{Policy, Storage};

/// What the runtime asks of a web engine.
pub trait Engine {
    /// Runs `injection`'s scripts in the isolated world of its extension in the active document of
    /// `view`. The engine drops the request if the document has moved on from `document`, or if
    /// `injection.generation` is older than the newest revocation.
    fn run_scripts(&mut self, view: u64, document: &DocumentContext, injection: &Injection);

    /// Forgets every world of `extension` in every view and refuses work for it planned under a
    /// generation older than `floor`.
    fn revoke(&mut self, extension: &ExtensionId, floor: Generation);

    /// Registers and starts the background service worker described by `start`, replacing any earlier one of the
    /// extension. The engine runs it in a process of its own, loads its script from the package through the resource
    /// provider, and refuses a generation below the newest revocation.
    fn start_worker(&mut self, start: &WorkerStart);

    /// Sends the extension's worker an event, starting it first if it went idle. Refused for an extension with no
    /// worker, which includes one that was revoked.
    fn send_worker_event(&mut self, extension: &ExtensionId, event: WorkerEvent);

    /// Tells the engine what it may let `extension`'s contexts see of it, and that it is enabled at that generation.
    /// The engine runs content scripts and opens `chrome.runtime` contexts only for an extension registered here, at
    /// the generation of the work, so a registration says what the browser process stands behind. Registering again
    /// replaces the earlier one; a revocation forgets it. Returns whether the engine took all of it, the granted hosts
    /// included: a registration that was not taken is not remembered, so the next attempt sends it again.
    fn register_extension(&mut self, registration: &Registration) -> bool;

    /// Delivers a `chrome.runtime` lifecycle event to the extension's listeners, starting its worker if it went idle.
    /// Returns whether the engine took it: one it refuses (a worker in backoff, say) is still owed.
    fn send_runtime_event(&mut self, extension: &ExtensionId, event: &RuntimeEvent) -> bool;
}

/// What the engine is told of an enabled extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub extension: ExtensionId,
    pub generation: Generation,
    /// The manifest as JSON, which is what `chrome.runtime.getManifest()` returns.
    pub manifest: String,
    pub allowed_in_private: bool,
    /// Match patterns of the hosts the extension's own pages and worker may read without those hosts' consent (CORS):
    /// the user's grants of its `host_permissions`. Sent with the registration, so the engine never holds a grant that
    /// the user has not made.
    pub network_hosts: Vec<String>,
    /// The API permissions the user granted that Elaris implements (`storage`, say), which decide what `chrome.*` the
    /// extension's contexts have.
    pub apis: Vec<String>,
    /// What every context of the extension needs to answer `runtime.getURL` and `chrome.i18n` without asking the
    /// browser: JSON, see [`crate::environment`]. Never persisted, because it holds the per-session dynamic host.
    pub environment: String,
}

/// Why `runtime.onInstalled` fires. Chrome's other reasons (`chrome_update`, `shared_module_update`) have no
/// counterpart here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallReason {
    Install,
    Update { previous_version: String },
}

/// A `chrome.runtime` event of the extension as a whole, as opposed to one of its worker. It happens once per cause (the
/// install, the update, the browser starting), and never because a worker went idle and came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeEvent {
    Installed(InstallReason),
    Startup,
    /// `chrome.action.onClicked` details from a genuine browser toolbar activation.
    ActionClicked(serde_json::Value),
    /// The browser activated a tab in a window.
    TabsActivated(serde_json::Value),
    /// A tab changed; payload contains the three Chrome listener arguments as a JSON array.
    TabsUpdated(serde_json::Value),
    /// The browser removed a tab.
    TabsRemoved(serde_json::Value),
    /// The focused browser window changed.
    WindowsFocusChanged(serde_json::Value),
}

impl RuntimeEvent {
    /// The `details` object `onInstalled` listeners receive, as JSON. `onStartup` has none.
    pub fn details_json(&self) -> Option<String> {
        match self {
            Self::Installed(InstallReason::Install) => {
                Some(serde_json::json!({ "reason": "install" }).to_string())
            }
            Self::Installed(InstallReason::Update { previous_version }) => Some(
                serde_json::json!({ "reason": "update", "previousVersion": previous_version })
                    .to_string(),
            ),
            Self::Startup => None,
            Self::ActionClicked(details) => Some(details.to_string()),
            Self::TabsActivated(details)
            | Self::TabsUpdated(details)
            | Self::TabsRemoved(details)
            | Self::WindowsFocusChanged(details) => Some(details.to_string()),
        }
    }
}

/// The registration of an extension's background service worker, made from its manifest. The engine takes the
/// extension's identity and the generation from here and from nothing the worker says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerStart {
    pub extension: ExtensionId,
    pub generation: Generation,
    pub script: ResourcePath,
    pub kind: WorkerKind,
}

/// The events the browser can send a worker. Each is a lifecycle event with no payload; events that carry one (runtime
/// messages, alarms, tabs, storage) are added here, typed, and never as a script or a string for the worker to eval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerEvent {
    Install,
    Activate,
}

#[derive(Debug, Default)]
pub struct Controller {
    registry: Registry,
    state: RefCell<Delivery>,
    storage: Storage,
    /// Whether the application answers `chrome.tabs` and `chrome.windows`. Until it says so those namespaces are not
    /// offered at all, rather than offered and refused.
    browser_host: bool,
    browser: RefCell<BrowserApi>,
}

/// What the controller has told the engine, and what it still owes it.
#[derive(Debug, Default)]
struct Delivery {
    /// The generation and private-window grant the engine was last told for each extension.
    registered: BTreeMap<ExtensionId, (Generation, bool, Vec<String>, Vec<String>)>,
    /// `onInstalled` events that have not been delivered: the install or update that caused them is not repeated.
    installed: BTreeMap<ExtensionId, InstallReason>,
    /// Extensions the browser started with, which have not yet heard `onStartup`.
    startup: BTreeSet<ExtensionId>,
}

impl Controller {
    /// Takes over a registry. What it holds was there when the browser started, so each enabled extension owes its
    /// listeners `onStartup`, and `onInstalled` with reason `update` if it was restored at another version than it was saved at.
    pub fn new(mut registry: Registry) -> Self {
        let mut state = Delivery::default();
        let present: Vec<(ExtensionId, bool)> = registry
            .iter()
            .map(|extension| (extension.id().clone(), extension.is_enabled()))
            .collect();
        for (id, enabled) in present {
            if let Some(previous_version) = registry.take_previous_version(&id) {
                state
                    .installed
                    .insert(id.clone(), InstallReason::Update { previous_version });
            }
            // A start is owed only to an extension that runs: one enabled later in the session was not started.
            if enabled {
                state.startup.insert(id);
            }
        }
        Self {
            registry,
            state: RefCell::new(state),
            storage: Storage::default(),
            browser_host: false,
            browser: RefCell::new(BrowserApi::default()),
        }
    }

    /// The application answers `chrome.tabs` and `chrome.windows` through [`Controller::browser_call`]; extensions
    /// registered from now on get those namespaces.
    pub fn with_browser_host(mut self) -> Self {
        self.browser_host = true;
        self
    }

    /// Answers one `chrome.tabs`/`chrome.windows` call as the JSON the engine sends back. The application's handler for
    /// the engine's host-call channel calls this with its view of the browser.
    pub fn browser_call(
        &self,
        host: &mut dyn BrowserHost,
        extension: &str,
        request: &str,
    ) -> String {
        self.browser
            .borrow_mut()
            .handle_json(&self.registry, host, extension, request)
    }

    /// Answers one call arriving over the engine's host-call channel: a `chrome.tabs`/`chrome.windows` call
    /// (`"op":"host"`) goes to the browser, anything else is `chrome.storage`. What the engine stamped on the request
    /// (`trusted`) is what both go by.
    pub fn answer(&self, host: &mut dyn BrowserHost, extension: &str, request: &str) -> String {
        if request.contains(r#""op":"host""#)
            && serde_json::from_str::<serde_json::Value>(request)
                .is_ok_and(|value| value.get("op").and_then(|op| op.as_str()) == Some("host"))
        {
            return self.browser_call(host, extension, request);
        }
        self.storage.handle_json(extension, request)
    }

    /// The user acted on `extension` in `tab`, which shows `url`: it may read that tab until it leaves the origin
    /// (`activeTab`). Ignored for an extension that did not ask for the permission or is not allowed it.
    pub fn grant_active_tab(&self, extension: &ExtensionId, tab: u64, url: &Url) {
        let allowed = self.registry.get(extension).is_some_and(|extension| {
            extension.is_enabled()
                && ApiPermission::parse("activeTab")
                    .is_ok_and(|permission| extension.grants().allows_api(&permission))
        });
        if allowed {
            self.browser
                .borrow_mut()
                .active_tab
                .grant(extension, tab, url);
        }
    }

    /// Builds a policy-checked `Tab` for a browser toolbar action and grants `activeTab` from that user gesture.
    pub fn action_tab_json(
        &self,
        host: &mut dyn BrowserHost,
        extension: &str,
        tab: u64,
    ) -> Result<serde_json::Value, String> {
        self.browser
            .borrow_mut()
            .action_tab_json(&self.registry, host, extension, tab)
    }

    /// Dispatches a toolbar click to the enabled extension's worker after the browser has validated the gesture.
    pub fn dispatch_action_clicked(
        &self,
        engine: &mut impl Engine,
        extension: &str,
        details: serde_json::Value,
    ) -> bool {
        let Ok(id) = ExtensionId::parse(extension) else {
            return false;
        };
        if !self
            .registry
            .get(&id)
            .is_some_and(|extension| extension.is_enabled())
        {
            return false;
        }
        engine.send_runtime_event(&id, &RuntimeEvent::ActionClicked(details))
    }

    /// Delivers a trusted browser tab/window change to each extension that may observe it. Private events stay within
    /// the extension's private-browsing grant; a hidden private focused window becomes Chromium's WINDOW_ID_NONE.
    pub fn dispatch_browser_event(
        &self,
        engine: &mut impl Engine,
        host: &mut dyn BrowserHost,
        event: &BrowserEvent,
    ) {
        let ids: Vec<ExtensionId> = self
            .registry
            .enabled()
            .map(|extension| extension.id().clone())
            .collect();
        for id in ids {
            let Some(extension) = self
                .registry
                .get(&id)
                .filter(|extension| extension.is_enabled())
            else {
                continue;
            };
            let private_allowed = extension.grants().allows_private_browsing();
            let has_tabs = extension
                .grants()
                .api_names()
                .iter()
                .any(|api| api == "tabs");
            let has_windows = extension
                .grants()
                .api_names()
                .iter()
                .any(|api| api == "windows");
            let delivered = match event {
                BrowserEvent::TabsActivated {
                    tab_id,
                    window_id,
                    private,
                } if has_tabs && (!private || private_allowed) => {
                    Some(RuntimeEvent::TabsActivated(
                        serde_json::json!([{ "tabId": tab_id, "windowId": window_id }]),
                    ))
                }
                BrowserEvent::TabsUpdated {
                    tab_id,
                    change_info,
                    private,
                } if has_tabs && (!private || private_allowed) => self
                    .browser
                    .borrow_mut()
                    .updated_event_tab_json(&self.registry, host, id.as_str(), *tab_id, change_info)
                    .ok()
                    .map(|(change_info, tab)| {
                        RuntimeEvent::TabsUpdated(serde_json::json!([tab_id, change_info, tab]))
                    }),
                BrowserEvent::TabsRemoved {
                    tab_id,
                    window_id,
                    is_window_closing,
                    private,
                } if has_tabs && (!private || private_allowed) => Some(RuntimeEvent::TabsRemoved(
                    serde_json::json!([tab_id, { "windowId": window_id, "isWindowClosing": is_window_closing }]),
                )),
                BrowserEvent::WindowsFocusChanged { window_id, private } if has_windows => {
                    Some(RuntimeEvent::WindowsFocusChanged(serde_json::json!([
                        if *private && !private_allowed {
                            -1_i64
                        } else {
                            window_id.map_or(-1_i64, |id| i64::try_from(id).unwrap_or(-1))
                        }
                    ])))
                }
                _ => None,
            };
            if let Some(event) = delivered {
                let _ = engine.send_runtime_event(&id, &event);
            }
        }
    }

    /// A tab committed `url`, or closed (`None`): `activeTab` grants that no longer hold end.
    pub fn tab_committed(&self, tab: u64, url: Option<&Url>) {
        let mut browser = self.browser.borrow_mut();
        match url {
            Some(url) => browser.active_tab.navigated(tab, url),
            None => browser.active_tab.tab_closed(tab),
        }
    }

    /// Where `chrome.storage` data is kept. Until this is set it is held in memory only. The engine is given a clone of
    /// the same store (`storage()`), so what it answers from and what the controller clears are one.
    pub fn with_storage(mut self, storage: Storage) -> Self {
        self.storage = storage;
        self
    }

    /// The store behind `chrome.storage`; a clone shares its data.
    pub fn storage(&self) -> Storage {
        self.storage.clone()
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn install_unpacked(
        &mut self,
        directory: &std::path::Path,
        policy: GrantPolicy,
    ) -> Result<ExtensionId, ExtensionError> {
        let id = self.registry.install_unpacked(directory, policy)?;
        // A new install is the cause of `onInstalled`; it is not a browser start, so no `onStartup` is owed.
        self.state
            .get_mut()
            .installed
            .insert(id.clone(), InstallReason::Install);
        Ok(id)
    }

    pub fn enable(&mut self, id: &ExtensionId) -> Result<(), ExtensionError> {
        self.registry.set_enabled(id, true).map(drop)
    }

    /// Starts the background service worker of an enabled extension that has one, at its current generation. Called
    /// after `enable`, once the engine is up, and for every enabled extension a restored profile brings back. Does
    /// nothing for a disabled extension or one without a worker.
    pub fn start_background(
        &self,
        engine: &mut impl Engine,
        id: &ExtensionId,
    ) -> Result<(), ExtensionError> {
        let extension = self
            .registry
            .get(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.clone()))?;
        if !extension.is_enabled() {
            return Ok(());
        }
        self.register(engine, extension)?;
        let Some(background) = &extension.manifest().background else {
            // Nothing listens for the lifecycle events of an extension with no worker.
            let mut state = self.state.borrow_mut();
            state.installed.remove(id);
            state.startup.remove(id);
            return Ok(());
        };
        engine.start_worker(&WorkerStart {
            extension: id.clone(),
            generation: extension.generation(),
            script: background.script.clone(),
            kind: background.kind,
        });
        engine.send_worker_event(id, WorkerEvent::Install);
        engine.send_worker_event(id, WorkerEvent::Activate);

        // Owed once: forgotten when the engine takes it, so a worker that starts again later does not hear it again, and
        // kept when the engine refuses it, so a later start delivers it.
        let (installed, startup) = {
            let state = self.state.borrow();
            (state.installed.get(id).cloned(), state.startup.contains(id))
        };
        if let Some(reason) = installed
            && engine.send_runtime_event(id, &RuntimeEvent::Installed(reason))
        {
            self.state.borrow_mut().installed.remove(id);
        }
        if startup && engine.send_runtime_event(id, &RuntimeEvent::Startup) {
            self.state.borrow_mut().startup.remove(id);
        }
        Ok(())
    }

    /// Tells the engine about an enabled extension unless it already has that, at this generation and grant.
    fn register(
        &self,
        engine: &mut impl Engine,
        extension: &Extension,
    ) -> Result<(), ExtensionError> {
        let current = (
            extension.generation(),
            extension.grants().allows_private_browsing(),
            extension.grants().network_hosts(extension.manifest()),
            extension.grants().api_names(),
        );
        if self.state.borrow().registered.get(extension.id()) == Some(&current) {
            return Ok(());
        }
        let allows = |name: &str| {
            ApiPermission::parse(name)
                .is_ok_and(|permission| extension.grants().allows_api(&permission))
        };
        self.storage.set_policy(
            extension.id().as_str(),
            Policy {
                storage: allows("storage"),
                unlimited: allows("unlimitedStorage"),
            },
        );
        let mut apis = current.3.clone();
        if self.browser_host {
            for namespace in ["tabs", "windows"] {
                if !apis.iter().any(|name| name == namespace) {
                    apis.push(namespace.to_owned());
                }
            }
        }
        let delivered = engine.register_extension(&Registration {
            extension: extension.id().clone(),
            generation: current.0,
            manifest: extension
                .package()
                .manifest_json_localised(self.registry.ui_locale())?,
            allowed_in_private: current.1,
            network_hosts: current.2.clone(),
            apis,
            environment: crate::environment::json(extension, self.registry.ui_locale())?,
        });
        if !delivered {
            return Ok(());
        }
        self.state
            .borrow_mut()
            .registered
            .insert(extension.id().clone(), current);
        Ok(())
    }

    /// The engine forgets an extension when it is revoked, so the next registration must be sent again.
    fn forget(&mut self, id: &ExtensionId) {
        self.state.get_mut().registered.remove(id);
        self.browser.get_mut().active_tab.extension_ended(id);
        // Every unload clears an extension's `storage.session`, as Chromium's does; `local` stays.
        self.storage.end_session(id.as_str());
    }

    /// Allows or withdraws access in private windows. Withdrawing it has the engine drop the
    /// extension's worlds, since private documents may already be running its scripts.
    pub fn set_private_browsing(
        &mut self,
        engine: &mut impl Engine,
        id: &ExtensionId,
        allowed: bool,
    ) -> Result<(), ExtensionError> {
        if let Some(floor) = self.registry.set_private_browsing(id, allowed)? {
            engine.revoke(id, floor);
            self.forget(id);
            // The revocation ended the worker; the extension is still enabled, so it runs again under the new grant.
            self.start_background(engine, id)?;
        } else if allowed
            && let Some(extension) = self.registry.get(id)
            && extension.is_enabled()
        {
            // A new grant restarts nothing, but the engine must know it, or an extension with no content scripts
            // would never be refreshed and its private pages would get no `chrome`.
            self.register(engine, extension)?;
        }
        Ok(())
    }

    /// Allows or withdraws access to `file:` pages. Denied until granted; withdrawing it has the
    /// engine drop the extension's worlds, as local pages may already be running its scripts.
    pub fn set_file_access(
        &mut self,
        engine: &mut impl Engine,
        id: &ExtensionId,
        allowed: bool,
    ) -> Result<(), ExtensionError> {
        if let Some(floor) = self.registry.set_file_access(id, allowed)? {
            engine.revoke(id, floor);
            self.forget(id);
            self.start_background(engine, id)?;
        }
        Ok(())
    }

    /// Disables an extension and has the engine drop its worlds.
    pub fn disable(
        &mut self,
        engine: &mut impl Engine,
        id: &ExtensionId,
    ) -> Result<(), ExtensionError> {
        let floor = self.registry.set_enabled(id, false)?;
        engine.revoke(id, floor);
        self.forget(id);
        Ok(())
    }

    /// Removes an extension and has the engine drop its worlds.
    pub fn uninstall(
        &mut self,
        engine: &mut impl Engine,
        id: &ExtensionId,
    ) -> Result<(), ExtensionError> {
        // Disabled first, as `disable` does: if the stored data cannot be deleted the extension stays installed but
        // off, so the uninstall can be tried again, enabling it starts a new generation, and nothing that was meant to
        // go returns with a reinstall. Nothing can write to the data now: its worlds are gone.
        let floor = self.registry.set_enabled(id, false)?;
        engine.revoke(id, floor);
        self.forget(id);
        self.storage
            .remove(id.as_str())
            .map_err(|error| ExtensionError::StoredData(id.clone(), error))?;
        self.registry.uninstall(id)?;
        let state = self.state.get_mut();
        state.installed.remove(id);
        state.startup.remove(id);
        Ok(())
    }

    /// Runs the scripts that apply to a document at `run_at`. Returns the extensions whose scripts
    /// could not be read, so the caller can tell the user instead of failing silently.
    pub fn document_reached(
        &self,
        engine: &mut impl Engine,
        view: u64,
        document: &DocumentContext,
        run_at: RunAt,
    ) -> Vec<Skipped> {
        let mut plan = injection::plan(&self.registry, document, run_at);
        for injection in &plan.injections {
            // An extension whose scripts run is one the engine has been told about, whether or not it has a worker.
            if let Some(extension) = self.registry.get(&injection.extension)
                && let Err(error) = self.register(engine, extension)
            {
                eprintln!(
                    "extension {}: could not register: {error}",
                    injection.extension
                );
                plan.skipped.push(Skipped {
                    extension: injection.extension.clone(),
                    error,
                });
                continue;
            }
            engine.run_scripts(view, document, injection);
        }
        plan.skipped
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use url::Url;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        ran: Vec<(u64, String)>,
        revoked: Vec<(ExtensionId, Generation)>,
        started: Vec<WorkerStart>,
        events: Vec<(ExtensionId, WorkerEvent)>,
        registered: Vec<Registration>,
        runtime: Vec<(ExtensionId, RuntimeEvent)>,
        refuse_runtime_events: bool,
        refuse_registration: bool,
    }

    impl Engine for Recorder {
        fn run_scripts(&mut self, view: u64, _: &DocumentContext, injection: &Injection) {
            self.ran.push((view, injection.scripts[0].source.clone()));
        }

        fn revoke(&mut self, extension: &ExtensionId, floor: Generation) {
            self.revoked.push((extension.clone(), floor));
        }

        fn start_worker(&mut self, start: &WorkerStart) {
            self.started.push(start.clone());
        }

        fn send_worker_event(&mut self, extension: &ExtensionId, event: WorkerEvent) {
            self.events.push((extension.clone(), event));
        }

        fn register_extension(&mut self, registration: &Registration) -> bool {
            self.registered.push(registration.clone());
            !self.refuse_registration
        }

        fn send_runtime_event(&mut self, extension: &ExtensionId, event: &RuntimeEvent) -> bool {
            if self.refuse_runtime_events {
                return false;
            }
            self.runtime.push((extension.clone(), event.clone()));
            true
        }
    }

    fn document() -> DocumentContext {
        DocumentContext {
            id: crate::DocumentId {
                namespace: 1,
                local: 1,
            },
            url: Url::parse("http://127.0.0.1/").unwrap(),
            is_private: false,
            is_top_frame: true,
        }
    }

    fn controller() -> (tempfile::TempDir, Controller, ExtensionId) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1",
                "content_scripts":[{"matches":["http://127.0.0.1/*"],"js":["a.js"]}]}"#,
        )
        .unwrap();
        fs::write(directory.path().join("a.js"), "A").unwrap();
        let mut controller = Controller::default();
        let id = controller
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        (directory, controller, id)
    }

    fn worker_controller() -> (tempfile::TempDir, Controller, ExtensionId) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1",
                "background":{"service_worker":"sw.js","type":"module"}}"#,
        )
        .unwrap();
        fs::write(directory.path().join("sw.js"), "").unwrap();
        let mut controller = Controller::default();
        let id = controller
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        (directory, controller, id)
    }

    #[test]
    fn action_click_events_reach_only_an_enabled_extension() {
        let (_directory, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        let details = serde_json::json!({"id": 11, "url": "https://example.test/"});

        assert!(!controller.dispatch_action_clicked(&mut engine, id.as_str(), details.clone()));
        controller.enable(&id).unwrap();
        assert!(controller.dispatch_action_clicked(&mut engine, id.as_str(), details.clone()));
        assert_eq!(
            engine.runtime.last(),
            Some(&(id.clone(), RuntimeEvent::ActionClicked(details)))
        );

        controller.disable(&mut engine, &id).unwrap();
        assert!(!controller.dispatch_action_clicked(
            &mut engine,
            id.as_str(),
            serde_json::json!({"id": 11})
        ));
    }

    #[test]
    fn a_worker_starts_only_for_an_enabled_extension_that_has_one() {
        let (_guard, mut worker, id) = worker_controller();
        let mut engine = Recorder::default();
        worker.start_background(&mut engine, &id).unwrap();
        assert!(engine.started.is_empty(), "started while disabled");

        worker.enable(&id).unwrap();
        worker.start_background(&mut engine, &id).unwrap();
        let start = &engine.started[0];
        assert_eq!(start.script.as_str(), "sw.js");
        assert_eq!(start.kind, WorkerKind::Module);
        assert_eq!(
            start.generation,
            worker.registry().get(&id).unwrap().generation()
        );
        assert_eq!(
            engine
                .events
                .iter()
                .map(|(_, event)| *event)
                .collect::<Vec<_>>(),
            [WorkerEvent::Install, WorkerEvent::Activate]
        );

        // An extension with no worker has nothing to start.
        let (_other_guard, mut other, other_id) = controller();
        other.enable(&other_id).unwrap();
        let mut quiet = Recorder::default();
        other.start_background(&mut quiet, &other_id).unwrap();
        assert!(quiet.started.is_empty());
    }

    #[test]
    fn disabling_revokes_the_worker_and_nothing_starts_it_again() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.disable(&mut engine, &id).unwrap();
        assert_eq!(engine.revoked.len(), 1);
        controller.start_background(&mut engine, &id).unwrap();
        assert!(engine.started.is_empty());
    }

    #[test]
    fn withdrawing_a_grant_restarts_the_worker_under_the_new_generation() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.set_file_access(&mut engine, &id, true).unwrap();
        controller.set_file_access(&mut engine, &id, false).unwrap();
        let floor = engine.revoked.last().unwrap().1;
        assert_eq!(engine.started.last().unwrap().generation, floor);
    }

    #[test]
    fn nothing_runs_until_the_extension_is_enabled() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert!(engine.ran.is_empty());

        controller.enable(&id).unwrap();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.ran, [(1, "A".to_owned())]);
    }

    #[test]
    fn disabling_revokes_at_the_new_generation_and_stops_new_injections() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        let enabled = controller.registry().get(&id).unwrap().generation();
        controller.disable(&mut engine, &id).unwrap();

        let (revoked, floor) = &engine.revoked[0];
        assert_eq!(revoked, &id);
        // Work planned while enabled is older than the floor, so the engine refuses it.
        assert!(floor.get() > enabled.get());
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert!(engine.ran.is_empty());
    }

    #[test]
    fn uninstalling_revokes_above_every_generation_it_had_and_forgets() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        let enabled = controller.registry().get(&id).unwrap().generation();
        controller.uninstall(&mut engine, &id).unwrap();

        assert!(engine.revoked[0].1.get() > enabled.get());
        assert!(controller.registry().iter().next().is_none());
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert!(engine.ran.is_empty());
    }

    fn runtime_events(engine: &Recorder) -> Vec<RuntimeEvent> {
        engine
            .runtime
            .iter()
            .map(|(_, event)| event.clone())
            .collect()
    }

    #[test]
    fn a_new_install_is_announced_once_and_a_restart_of_the_worker_is_not() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(
            runtime_events(&engine),
            [RuntimeEvent::Installed(InstallReason::Install)],
            "a fresh install is an install and not a browser start"
        );

        // The worker went idle and came back, or a grant changed and it was started again: neither is an event.
        controller.start_background(&mut engine, &id).unwrap();
        controller.set_file_access(&mut engine, &id, true).unwrap();
        controller.set_file_access(&mut engine, &id, false).unwrap();
        assert_eq!(runtime_events(&engine).len(), 1);
        assert!(engine.started.len() >= 3, "the worker was started again");
    }

    #[test]
    fn nothing_is_announced_to_a_disabled_extension_until_it_is_enabled() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.start_background(&mut engine, &id).unwrap();
        assert!(engine.runtime.is_empty() && engine.registered.is_empty());

        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(engine.runtime.len(), 1);
    }

    #[test]
    fn a_browser_start_announces_startup_once_and_an_update_announces_the_old_version() {
        let (directory, mut first, id) = worker_controller();
        first.enable(&id).unwrap();
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        first.registry().save(&file).unwrap();

        // The next start finds the same version: only `onStartup`.
        let (registry, failures) = Registry::restore(&file).unwrap();
        assert!(failures.is_empty());
        let same = Controller::new(registry);
        let mut engine = Recorder::default();
        same.start_background(&mut engine, &id).unwrap();
        same.start_background(&mut engine, &id).unwrap();
        assert_eq!(runtime_events(&engine), [RuntimeEvent::Startup]);

        // The package changed between starts: an update from the version that was saved, and the start as well.
        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"2",
                "background":{"service_worker":"sw.js","type":"module"}}"#,
        )
        .unwrap();
        let (registry, _) = Registry::restore(&file).unwrap();
        let updated = Controller::new(registry);
        let mut engine = Recorder::default();
        updated.start_background(&mut engine, &id).unwrap();
        assert_eq!(
            runtime_events(&engine),
            [
                RuntimeEvent::Installed(InstallReason::Update {
                    previous_version: "1".to_owned()
                }),
                RuntimeEvent::Startup
            ]
        );
    }

    #[test]
    fn the_details_listeners_receive_name_the_reason() {
        assert_eq!(
            RuntimeEvent::Installed(InstallReason::Install)
                .details_json()
                .as_deref(),
            Some(r#"{"reason":"install"}"#)
        );
        let update = RuntimeEvent::Installed(InstallReason::Update {
            previous_version: "1.0".to_owned(),
        });
        assert_eq!(
            update.details_json().as_deref(),
            Some(r#"{"previousVersion":"1.0","reason":"update"}"#)
        );
        assert_eq!(RuntimeEvent::Startup.details_json(), None);
    }

    #[test]
    fn the_engine_is_told_what_an_extension_is_once_per_generation_and_grant() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(engine.registered.len(), 1);
        let first = &engine.registered[0];
        assert_eq!(first.extension, id);
        assert!(!first.allowed_in_private);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&first.manifest).unwrap()["version"],
            "1"
        );

        // Allowing private windows changes what the engine may let contexts do, without advancing the generation.
        controller
            .set_private_browsing(&mut engine, &id, true)
            .unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert!(engine.registered.last().unwrap().allowed_in_private);
        // Withdrawing it revokes, so the engine forgot, and registers again at the new generation.
        let before = engine.registered.len();
        controller
            .set_private_browsing(&mut engine, &id, false)
            .unwrap();
        assert_eq!(engine.registered.len(), before + 1);
        assert_eq!(
            engine.registered.last().unwrap().generation,
            engine.revoked.last().unwrap().1
        );
    }

    fn storage_controller(
        permissions: &str,
        policy: GrantPolicy,
    ) -> (
        tempfile::TempDir,
        Controller,
        ExtensionId,
        tempfile::TempDir,
    ) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            format!(
                r#"{{"manifest_version":3,"name":"t","version":"1","permissions":{permissions},
                    "content_scripts":[{{"matches":["http://127.0.0.1/*"],"js":["a.js"]}}]}}"#
            ),
        )
        .unwrap();
        fs::write(directory.path().join("a.js"), "A").unwrap();
        let data = tempfile::tempdir().unwrap();
        let mut controller = Controller::default().with_storage(Storage::new(data.path()));
        let id = controller
            .install_unpacked(directory.path(), policy)
            .unwrap();
        controller.enable(&id).unwrap();
        (directory, controller, id, data)
    }

    fn set_item(controller: &Controller, id: &ExtensionId, area: &str, item: &str) -> String {
        controller.storage().handle_json(
            id.as_str(),
            &format!(r#"{{"area":"{area}","trusted":true,"op":"set","items":{{"{item}":1}}}}"#),
        )
    }

    fn keys(controller: &Controller, id: &ExtensionId, area: &str) -> String {
        controller.storage().handle_json(
            id.as_str(),
            &format!(r#"{{"area":"{area}","trusted":true,"op":"getKeys"}}"#),
        )
    }

    #[test]
    fn the_engine_is_told_which_apis_were_granted_and_storage_answers_only_for_a_granted_extension()
    {
        let (_directory, controller, id, _data) =
            storage_controller(r#"["storage","bookmarks"]"#, GrantPolicy::Requested);
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered[0].apis, ["storage"]);
        assert!(set_item(&controller, &id, "local", "a").contains(r#""ok":null"#));

        let (_directory, controller, id, _data) =
            storage_controller(r#"["storage"]"#, GrantPolicy::Nothing);
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert!(engine.registered.is_empty() || engine.registered[0].apis.is_empty());
        controller.start_background(&mut engine, &id).unwrap();
        assert!(set_item(&controller, &id, "local", "a").contains("error"));
    }

    #[test]
    fn tabs_and_windows_are_offered_only_when_the_application_answers_them() {
        let (_directory, controller, _id, _data) =
            storage_controller(r#"["storage"]"#, GrantPolicy::Requested);
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered[0].apis, ["storage"]);

        let (_directory, controller, _id, _data) =
            storage_controller(r#"["storage","tabs"]"#, GrantPolicy::Requested);
        let controller = controller.with_browser_host();
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        // `tabs` the permission and the namespaces of a host that answers them are one name; none is repeated.
        assert_eq!(engine.registered[0].apis, ["storage", "tabs", "windows"]);

        let (_directory, controller, _id, _data) =
            storage_controller(r#"[]"#, GrantPolicy::Requested);
        let controller = controller.with_browser_host();
        let mut engine = Recorder::default();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        // The namespaces need no permission, as in Chromium; what a call may read still does.
        assert_eq!(engine.registered[0].apis, ["tabs", "windows"]);
    }

    #[test]
    fn unlimited_storage_is_passed_to_the_store_only_when_granted() {
        let (_directory, controller, id, _data) =
            storage_controller(r#"["storage"]"#, GrantPolicy::Requested);
        let mut engine = Recorder::default();
        controller.start_background(&mut engine, &id).unwrap();
        let big = "x".repeat(crate::QUOTA_BYTES);
        let request =
            format!(r#"{{"area":"local","trusted":true,"op":"set","items":{{"k":"{big}"}}}}"#);
        assert!(
            controller
                .storage()
                .handle_json(id.as_str(), &request)
                .contains("quota exceeded")
        );

        let (_directory, controller, id, _data) =
            storage_controller(r#"["storage","unlimitedStorage"]"#, GrantPolicy::Requested);
        controller.start_background(&mut engine, &id).unwrap();
        assert!(
            controller
                .storage()
                .handle_json(id.as_str(), &request)
                .contains(r#""ok":null"#)
        );
    }

    #[test]
    fn every_unload_clears_session_storage_and_keeps_local_until_the_extension_is_removed() {
        let (_directory, mut controller, id, data) =
            storage_controller(r#"["storage"]"#, GrantPolicy::Requested);
        let mut engine = Recorder::default();
        controller.start_background(&mut engine, &id).unwrap();
        set_item(&controller, &id, "local", "l");
        set_item(&controller, &id, "session", "s");
        assert!(keys(&controller, &id, "session").contains(r#""s""#));

        controller.disable(&mut engine, &id).unwrap();
        assert!(!keys(&controller, &id, "session").contains(r#""s""#));
        assert!(keys(&controller, &id, "local").contains(r#""l""#));

        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        controller
            .set_private_browsing(&mut engine, &id, true)
            .unwrap();
        set_item(&controller, &id, "session", "s");
        // Withdrawing a grant reloads the extension, and so unloads it.
        controller
            .set_private_browsing(&mut engine, &id, false)
            .unwrap();
        assert!(!keys(&controller, &id, "session").contains(r#""s""#));
        assert!(keys(&controller, &id, "local").contains(r#""l""#));

        assert!(data.path().join(id.as_str()).exists());
        controller.uninstall(&mut engine, &id).unwrap();
        assert!(!data.path().join(id.as_str()).exists());
    }

    #[test]
    fn the_engine_is_told_only_the_hosts_the_user_granted_of_its_host_permissions() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1",
                "host_permissions":["https://api.test/*"],
                "optional_host_permissions":["https://later.test/*"],
                "content_scripts":[{"matches":["https://page.test/*"],"js":["a.js"]}]}"#,
        )
        .unwrap();
        std::fs::write(directory.path().join("a.js"), "1").unwrap();
        for (policy, hosts) in [
            (GrantPolicy::Requested, vec!["https://api.test/*"]),
            (GrantPolicy::Nothing, vec![]),
        ] {
            let mut registry = Registry::default();
            let id = registry.install_unpacked(directory.path(), policy).unwrap();
            let mut controller = Controller::new(registry);
            let mut engine = Recorder::default();
            controller.enable(&id).unwrap();
            controller.start_background(&mut engine, &id).unwrap();
            // A content script's pages are where it runs, and an optional host is not granted until it is asked for.
            assert_eq!(engine.registered[0].network_hosts, hosts, "{policy:?}");
        }
    }

    #[test]
    fn scripts_run_only_for_an_extension_the_engine_was_told_about() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        // No worker and no start_background: planning a run is what registers it.
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered.len(), 1);
        assert_eq!(engine.ran.len(), 1);
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered.len(), 1, "registered again for nothing");

        // After a revocation the engine has forgotten it, so the next run registers it again.
        controller.disable(&mut engine, &id).unwrap();
        controller.enable(&id).unwrap();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered.len(), 2);
    }

    #[test]
    fn a_registration_the_engine_did_not_take_is_sent_again() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder {
            refuse_registration: true,
            ..Recorder::default()
        };
        controller.enable(&id).unwrap();
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(
            engine.registered.len(),
            2,
            "a failed delivery was remembered"
        );
        engine.refuse_registration = false;
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        controller.document_reached(&mut engine, 1, &document(), RunAt::DocumentIdle);
        assert_eq!(engine.registered.len(), 3);
    }

    #[test]
    fn an_extension_with_no_worker_is_registered_and_owed_no_events() {
        let (_guard, mut controller, id) = controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(engine.registered.len(), 1);
        assert!(engine.started.is_empty() && engine.runtime.is_empty());
    }

    #[test]
    fn an_extension_enabled_after_the_browser_started_is_not_owed_onstartup() {
        let (_guard, first, id) = worker_controller();
        let state = tempfile::tempdir().unwrap();
        let file = state.path().join("extensions.json");
        // Saved while disabled, so it was not running when the browser started.
        first.registry().save(&file).unwrap();
        let (registry, _) = Registry::restore(&file).unwrap();
        let mut restored = Controller::new(registry);
        restored.enable(&id).unwrap();
        let mut engine = Recorder::default();
        restored.start_background(&mut engine, &id).unwrap();
        assert!(runtime_events(&engine).is_empty());
    }

    #[test]
    fn an_event_the_engine_refuses_is_still_owed() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder {
            refuse_runtime_events: true,
            ..Recorder::default()
        };
        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        assert!(runtime_events(&engine).is_empty());

        engine.refuse_runtime_events = false;
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(
            runtime_events(&engine),
            [RuntimeEvent::Installed(InstallReason::Install)]
        );
        controller.start_background(&mut engine, &id).unwrap();
        assert_eq!(runtime_events(&engine).len(), 1, "taken once, not again");
    }

    #[test]
    fn granting_private_access_tells_the_engine_without_restarting_the_worker() {
        let (_guard, mut controller, id) = worker_controller();
        let mut engine = Recorder::default();
        controller.enable(&id).unwrap();
        controller.start_background(&mut engine, &id).unwrap();
        let started = engine.started.len();
        controller
            .set_private_browsing(&mut engine, &id, true)
            .unwrap();
        assert!(engine.registered.last().unwrap().allowed_in_private);
        assert_eq!(engine.started.len(), started, "nothing restarted");
    }
}
