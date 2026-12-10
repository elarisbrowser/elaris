// SPDX-License-Identifier: GPL-3.0-only

//! The Ladybird side of `elaris-extensions`: how an injection plan reaches the renderer.
//!
//! The browser reads and plans; the renderer runs. [`run_request`] turns a planned injection into
//! the JSON `run` request that `elaris_ladybird_extension_run` forwards, and [`LadybirdEngine`]
//! implements [`elaris_extensions::Engine`] over a set of live views.

use elaris_extensions::{DocumentContext, Injection};
use serde_json::json;

/// The `run` request for `injection` in `document`. The renderer ignores it if the active document is
/// no longer the one with that ID, which a navigation to the same URL also changes.
pub fn run_request(document: &DocumentContext, injection: &Injection) -> String {
    let scripts: Vec<_> = injection
        .scripts
        .iter()
        .map(|script| json!({ "name": script.path.as_str(), "source": script.source }))
        .collect();
    json!({
        "op": "run",
        "extension": injection.extension.as_str(),
        "generation": injection.generation.get(),
        "document": { "namespace": document.id.namespace, "local": document.id.local },
        "scripts": scripts,
    })
    .to_string()
}

#[cfg(feature = "ladybird-bridge")]
pub use engine::{LadybirdEngine, Views, provide_resource};

#[cfg(feature = "ladybird-bridge")]
mod engine {
    use std::collections::HashMap;

    use elaris_extensions::{
        DocumentContext, Engine, Generation, Injection, Registration, RuntimeEvent, WorkerEvent,
        WorkerStart,
    };
    use elaris_webext_manifest::{ExtensionId, WorkerKind};

    use elaris_extensions::Registry;
    use elaris_extensions::resources::{Initiator, Request};

    use super::run_request;
    use crate::ladybird::{Ladybird, ProvidedResource, ResourceAsk, WebView};

    /// Answers the engine's request for a package file from the registry. The initiator is what the
    /// browser process holds for the asking document, so the policy never rests on a renderer's say-so.
    /// A refusal is silent: the engine is told only that the load failed, and the reason is logged.
    pub fn provide_resource(registry: &Registry, ask: &ResourceAsk) -> Option<ProvidedResource> {
        let initiator = match &ask.initiator {
            Some(origin) => Initiator::Origin(origin),
            None => Initiator::Browser,
        };
        let request = Request {
            url: &ask.url,
            initiator,
            private: ask.is_private,
        };
        match registry.load_resource(request) {
            Ok(resource) => Some(ProvidedResource {
                headers: resource
                    .headers()
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
                body: resource.body,
            }),
            Err(refusal) => {
                eprintln!("extension resource refused: {refusal}");
                None
            }
        }
    }

    /// The live views, by the ID the browser gave them. The application keeps its own map, so this is what the engine
    /// adapter asks rather than a particular collection.
    pub trait Views {
        fn view(&self, id: u64) -> Option<&WebView>;
    }

    impl Views for HashMap<u64, WebView> {
        fn view(&self, id: u64) -> Option<&WebView> {
            self.get(&id)
        }
    }

    /// Borrows the browser's application and views for the length of one lifecycle call.
    pub struct LadybirdEngine<'a> {
        pub browser: &'a mut Ladybird,
        pub views: &'a dyn Views,
    }

    impl Engine for LadybirdEngine<'_> {
        fn run_scripts(&mut self, view: u64, document: &DocumentContext, injection: &Injection) {
            let Some(view) = self.views.view(view) else {
                return;
            };
            if let Err(error) = view.extension_run(&run_request(document, injection)) {
                eprintln!("extension {}: {error}", injection.extension);
            }
        }

        fn start_worker(&mut self, start: &WorkerStart) {
            let script = format!("chrome-extension://{}/{}", start.extension, start.script);
            if let Err(error) = self.browser.extension_worker_start(
                start.extension.as_str(),
                start.generation.get(),
                &script,
                start.kind == WorkerKind::Module,
            ) {
                eprintln!(
                    "extension {}: could not start its worker: {error}",
                    start.extension
                );
            }
        }

        fn send_worker_event(&mut self, extension: &ExtensionId, event: WorkerEvent) {
            let kind = match event {
                WorkerEvent::Install => 0,
                WorkerEvent::Activate => 1,
            };
            if let Err(error) = self.browser.extension_event(extension.as_str(), kind) {
                eprintln!("extension {extension}: could not send {event:?}: {error}");
            }
        }

        fn register_extension(&mut self, registration: &Registration) -> bool {
            if let Err(error) = self.browser.extension_register(
                registration.extension.as_str(),
                registration.generation.get(),
                &registration.manifest,
                registration.allowed_in_private,
                &registration.apis,
            ) {
                eprintln!(
                    "extension {}: could not register: {error}",
                    registration.extension
                );
                return false;
            }
            if let Err(error) = self.browser.extension_set_environment(
                registration.extension.as_str(),
                registration.generation.get(),
                &registration.environment,
            ) {
                eprintln!(
                    "extension {}: could not set its environment: {error}",
                    registration.extension
                );
                return false;
            }
            // What the user granted of its host permissions, which the engine takes only for a registered extension.
            if let Err(error) = self.browser.extension_set_host_access(
                registration.extension.as_str(),
                registration.generation.get(),
                &registration.network_hosts,
            ) {
                eprintln!(
                    "extension {}: could not set its host access: {error}",
                    registration.extension
                );
                return false;
            }
            true
        }

        fn send_runtime_event(&mut self, extension: &ExtensionId, event: &RuntimeEvent) -> bool {
            let kind = match event {
                RuntimeEvent::Installed(_) => 0,
                RuntimeEvent::Startup => 1,
                RuntimeEvent::ActionClicked(_) => 2,
                RuntimeEvent::TabsActivated(_) => 3,
                RuntimeEvent::TabsUpdated(_) => 4,
                RuntimeEvent::TabsRemoved(_) => 5,
                RuntimeEvent::WindowsFocusChanged(_) => 6,
            };
            if let Err(error) = self.browser.extension_runtime_event(
                extension.as_str(),
                kind,
                event.details_json().as_deref(),
            ) {
                eprintln!("extension {extension}: could not send {event:?}: {error}");
                return false;
            }
            true
        }

        fn revoke(&mut self, extension: &ExtensionId, floor: Generation) {
            if let Err(error) = self
                .browser
                .extension_revoke(extension.as_str(), floor.get())
            {
                eprintln!("extension {extension}: could not revoke: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use elaris_extensions::{DocumentId, GrantPolicy, Registry, injection};
    use elaris_webext_manifest::RunAt;
    use url::Url;

    use super::*;

    #[test]
    fn a_planned_injection_becomes_a_run_request_for_that_document() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("manifest.json"),
            r#"{"manifest_version":3,"name":"t","version":"1",
                "content_scripts":[{"matches":["http://127.0.0.1/*"],"js":["a.js"]}]}"#,
        )
        .unwrap();
        std::fs::write(directory.path().join("a.js"), "document.title = \"x\";").unwrap();
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Requested)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        let document = DocumentContext {
            id: DocumentId {
                namespace: 3,
                local: 7,
            },
            url: Url::parse("http://127.0.0.1:9/page").unwrap(),
            is_private: false,
            is_top_frame: true,
        };
        let plan = injection::plan(&registry, &document, RunAt::DocumentIdle);

        let request: serde_json::Value =
            serde_json::from_str(&run_request(&document, &plan.injections[0])).unwrap();
        assert_eq!(request["op"], "run");
        assert_eq!(request["extension"], id.as_str());
        assert_eq!(request["document"]["namespace"], 3);
        assert_eq!(request["document"]["local"], 7);
        assert_eq!(request["scripts"][0]["name"], "a.js");
        assert_eq!(request["scripts"][0]["source"], "document.title = \"x\";");
        assert_eq!(
            request["generation"],
            registry.get(&id).unwrap().generation().get()
        );
    }
}
