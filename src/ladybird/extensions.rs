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
pub use engine::LadybirdEngine;

#[cfg(feature = "ladybird-bridge")]
mod engine {
    use std::collections::HashMap;

    use elaris_extensions::{DocumentContext, Engine, Generation, Injection};
    use elaris_webext_manifest::ExtensionId;

    use super::run_request;
    use crate::ladybird::{Ladybird, WebView};

    /// Borrows the browser's application and views for the length of one lifecycle call.
    pub struct LadybirdEngine<'a> {
        pub browser: &'a mut Ladybird,
        pub views: &'a HashMap<u64, WebView>,
    }

    impl Engine for LadybirdEngine<'_> {
        fn run_scripts(&mut self, view: u64, document: &DocumentContext, injection: &Injection) {
            let Some(view) = self.views.get(&view) else {
                return;
            };
            if let Err(error) = view.extension_run(&run_request(document, injection)) {
                eprintln!("extension {}: {error}", injection.extension);
            }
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
