// SPDX-License-Identifier: GPL-3.0-only

//! Connects the registry to an engine.
//!
//! [`Engine`] is everything the runtime needs from a web engine, so the same lifecycle logic drives
//! Ladybird in the browser and a recording fake in tests. The controller is the one place that turns
//! a lifecycle change into engine calls, which keeps enable, disable and removal from forgetting to
//! tell the engine. It borrows the engine for each call because the engine's views belong to the
//! browser, not to the extension runtime.

use elaris_webext_manifest::{ExtensionId, ResourcePath, RunAt, WorkerKind};

use crate::error::ExtensionError;
use crate::grants::GrantPolicy;
use crate::injection::{self, DocumentContext, Injection, Skipped};
use crate::registry::{Generation, Registry};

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
}

impl Controller {
    pub fn new(registry: Registry) -> Self {
        Self { registry }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn install_unpacked(
        &mut self,
        directory: &std::path::Path,
        policy: GrantPolicy,
    ) -> Result<ExtensionId, ExtensionError> {
        self.registry.install_unpacked(directory, policy)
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
        let Some(background) = &extension.manifest().background else {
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
        Ok(())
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
            // The revocation ended the worker; the extension is still enabled, so it runs again under the new grant.
            self.start_background(engine, id)?;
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
        Ok(())
    }

    /// Removes an extension and has the engine drop its worlds.
    pub fn uninstall(
        &mut self,
        engine: &mut impl Engine,
        id: &ExtensionId,
    ) -> Result<(), ExtensionError> {
        let extension = self.registry.uninstall(id)?;
        engine.revoke(id, extension.generation().successor());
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
        let plan = injection::plan(&self.registry, document, run_at);
        for injection in &plan.injections {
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
}
