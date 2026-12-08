// SPDX-License-Identifier: GPL-3.0-only

//! Connects the registry to an engine.
//!
//! [`Engine`] is everything the runtime needs from a web engine, so the same lifecycle logic drives
//! Ladybird in the browser and a recording fake in tests. The controller is the one place that turns
//! a lifecycle change into engine calls, which keeps enable, disable and removal from forgetting to
//! tell the engine.

use elaris_webext_manifest::{ExtensionId, RunAt};

use crate::error::ExtensionError;
use crate::grants::GrantPolicy;
use crate::injection::{self, DocumentContext, Injection, Skipped};
use crate::registry::Registry;

/// What the runtime asks of a web engine.
pub trait Engine {
    /// Runs `injection`'s scripts in the isolated world of its extension in the document `document`
    /// of `view`. The engine drops the request if `injection.generation` is no longer current.
    fn run_scripts(&mut self, view: u64, document: &DocumentContext, injection: &Injection);

    /// Forgets every world of `extension` in every view and refuses further work for it.
    fn revoke(&mut self, extension: &ExtensionId);
}

pub struct Controller<E: Engine> {
    registry: Registry,
    engine: E,
}

impl<E: Engine> Controller<E> {
    pub fn new(registry: Registry, engine: E) -> Self {
        Self { registry, engine }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn engine(&self) -> &E {
        &self.engine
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

    /// Disables an extension and has the engine drop its worlds.
    pub fn disable(&mut self, id: &ExtensionId) -> Result<(), ExtensionError> {
        self.registry.set_enabled(id, false)?;
        self.engine.revoke(id);
        Ok(())
    }

    /// Removes an extension and has the engine drop its worlds.
    pub fn uninstall(&mut self, id: &ExtensionId) -> Result<(), ExtensionError> {
        self.registry.uninstall(id)?;
        self.engine.revoke(id);
        Ok(())
    }

    /// Runs the scripts that apply to a document at `run_at`. Returns the extensions whose scripts
    /// could not be read, so the caller can tell the user instead of failing silently.
    pub fn document_reached(
        &mut self,
        view: u64,
        document: &DocumentContext,
        run_at: RunAt,
    ) -> Vec<Skipped> {
        let plan = injection::plan(&self.registry, document, run_at);
        for injection in &plan.injections {
            self.engine.run_scripts(view, document, injection);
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
        revoked: Vec<ExtensionId>,
    }

    impl Engine for Recorder {
        fn run_scripts(&mut self, view: u64, _: &DocumentContext, injection: &Injection) {
            self.ran.push((view, injection.scripts[0].source.clone()));
        }

        fn revoke(&mut self, extension: &ExtensionId) {
            self.revoked.push(extension.clone());
        }
    }

    fn document() -> DocumentContext {
        DocumentContext {
            url: Url::parse("http://127.0.0.1/").unwrap(),
            is_private: false,
            is_top_frame: true,
        }
    }

    fn controller() -> (tempfile::TempDir, Controller<Recorder>, ExtensionId) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1",
                "content_scripts":[{"matches":["http://127.0.0.1/*"],"js":["a.js"]}]}"#,
        )
        .unwrap();
        fs::write(directory.path().join("a.js"), "A").unwrap();
        let mut controller = Controller::new(Registry::default(), Recorder::default());
        let id = controller
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        (directory, controller, id)
    }

    #[test]
    fn nothing_runs_until_the_extension_is_enabled() {
        let (_guard, mut controller, id) = controller();
        controller.document_reached(1, &document(), RunAt::DocumentIdle);
        assert!(controller.engine().ran.is_empty());

        controller.enable(&id).unwrap();
        controller.document_reached(1, &document(), RunAt::DocumentIdle);
        assert_eq!(controller.engine().ran, [(1, "A".to_owned())]);
    }

    #[test]
    fn disabling_revokes_and_stops_new_injections() {
        let (_guard, mut controller, id) = controller();
        controller.enable(&id).unwrap();
        controller.disable(&id).unwrap();
        assert_eq!(controller.engine().revoked, [id]);
        controller.document_reached(1, &document(), RunAt::DocumentIdle);
        assert!(controller.engine().ran.is_empty());
    }

    #[test]
    fn uninstalling_revokes_and_forgets() {
        let (_guard, mut controller, id) = controller();
        controller.enable(&id).unwrap();
        controller.uninstall(&id).unwrap();
        assert_eq!(controller.engine().revoked, [id]);
        assert!(controller.registry().iter().next().is_none());
        controller.document_reached(1, &document(), RunAt::DocumentIdle);
        assert!(controller.engine().ran.is_empty());
    }
}
