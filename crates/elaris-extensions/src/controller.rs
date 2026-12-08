// SPDX-License-Identifier: GPL-3.0-only

//! Connects the registry to an engine.
//!
//! [`Engine`] is everything the runtime needs from a web engine, so the same lifecycle logic drives
//! Ladybird in the browser and a recording fake in tests. The controller is the one place that turns
//! a lifecycle change into engine calls, which keeps enable, disable and removal from forgetting to
//! tell the engine. It borrows the engine for each call because the engine's views belong to the
//! browser, not to the extension runtime.

use elaris_webext_manifest::{ExtensionId, RunAt};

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
    }

    impl Engine for Recorder {
        fn run_scripts(&mut self, view: u64, _: &DocumentContext, injection: &Injection) {
            self.ran.push((view, injection.scripts[0].source.clone()));
        }

        fn revoke(&mut self, extension: &ExtensionId, floor: Generation) {
            self.revoked.push((extension.clone(), floor));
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
