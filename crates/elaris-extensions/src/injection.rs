// SPDX-License-Identifier: GPL-3.0-only

//! Deciding which content scripts run in a document.
//!
//! The decision is made here, in the browser process, from the document's URL as the browser knows
//! it. The renderer is only told to run source it is handed; it never reads extension files and never
//! decides whether a script applies.

use elaris_webext_manifest::{ExtensionId, ResourcePath, RunAt};
use url::Url;

use crate::error::ExtensionError;
use crate::registry::{Extension, Generation, Registry};

/// The engine's cross-process ID of one document. Unlike its URL it names that document alone: a navigation to
/// the same address makes a new document with a new ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocumentId {
    pub namespace: u64,
    pub local: u64,
}

/// What the browser knows about a document that is about to be scripted.
#[derive(Clone, Debug)]
pub struct DocumentContext {
    pub id: DocumentId,
    pub url: Url,
    pub is_private: bool,
    pub is_top_frame: bool,
}

/// One script file, with its source already read through the package's containment checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSource {
    pub path: ResourcePath,
    pub source: String,
}

/// The most scripts one request carries; the renderer drops a request over it, so planning refuses first.
pub const MAX_SCRIPTS_PER_INJECTION: usize = 64;

/// The scripts of one extension for one document and one point in its life.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection {
    pub extension: ExtensionId,
    pub generation: Generation,
    pub run_at: RunAt,
    pub scripts: Vec<ScriptSource>,
}

/// Why an extension that had scripts for a document did not get to run them.
#[derive(Debug)]
pub struct Skipped {
    pub extension: ExtensionId,
    pub error: ExtensionError,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub injections: Vec<Injection>,
    pub skipped: Vec<Skipped>,
}

/// Plans the injections for `run_at` in `document`: scripts of enabled extensions whose patterns
/// match, whose grants cover the page, and that are allowed in this kind of window.
pub fn plan(registry: &Registry, document: &DocumentContext, run_at: RunAt) -> Plan {
    let mut plan = Plan::default();
    for extension in registry.enabled() {
        if !may_script(extension, document) {
            continue;
        }
        match injection_for(extension, document, run_at) {
            Ok(Some(injection)) => plan.injections.push(injection),
            Ok(None) => {}
            Err(error) => plan.skipped.push(Skipped {
                extension: extension.id().clone(),
                error,
            }),
        }
    }
    plan
}

fn may_script(extension: &Extension, document: &DocumentContext) -> bool {
    let grants = extension.grants();
    (!document.is_private || grants.allows_private_browsing()) && grants.allows_host(&document.url)
}

fn injection_for(
    extension: &Extension,
    document: &DocumentContext,
    run_at: RunAt,
) -> Result<Option<Injection>, ExtensionError> {
    let mut scripts = Vec::new();
    for script in &extension.manifest().content_scripts {
        let applies = script.run_at == run_at
            && (document.is_top_frame || script.all_frames)
            && script.matches_url(&document.url);
        if !applies {
            continue;
        }
        for path in &script.js {
            scripts.push(ScriptSource {
                path: path.clone(),
                source: extension.package().read_text(path)?,
            });
        }
    }
    if scripts.len() > MAX_SCRIPTS_PER_INJECTION {
        return Err(ExtensionError::TooManyScripts {
            count: scripts.len(),
            limit: MAX_SCRIPTS_PER_INJECTION,
        });
    }
    Ok((!scripts.is_empty()).then(|| Injection {
        extension: extension.id().clone(),
        generation: extension.generation(),
        run_at,
        scripts,
    }))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::grants::GrantPolicy;

    fn install(
        registry: &mut Registry,
        directory: &Path,
        manifest: &str,
        enable: bool,
    ) -> ExtensionId {
        fs::write(directory.join("manifest.json"), manifest).unwrap();
        fs::write(directory.join("a.js"), "A").unwrap();
        fs::write(directory.join("b.js"), "B").unwrap();
        let id = registry
            .install_unpacked(directory, GrantPolicy::Requested)
            .unwrap();
        if enable {
            registry.set_enabled(&id, true).unwrap();
        }
        id
    }

    fn manifest(scripts: &str) -> String {
        format!(
            r#"{{"manifest_version":3,"name":"t","version":"1","content_scripts":[{scripts}]}}"#
        )
    }

    fn document(url: &str) -> DocumentContext {
        DocumentContext {
            id: DocumentId {
                namespace: 1,
                local: 1,
            },
            url: Url::parse(url).unwrap(),
            is_private: false,
            is_top_frame: true,
        }
    }

    const SCRIPT: &str = r#"{"matches":["http://127.0.0.1/*"],"js":["a.js"]}"#;

    #[test]
    fn matching_pages_get_the_scripts_source() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let id = install(&mut registry, directory.path(), &manifest(SCRIPT), true);

        let plan = plan(
            &registry,
            &document("http://127.0.0.1:8000/x"),
            RunAt::DocumentIdle,
        );
        assert_eq!(plan.injections.len(), 1);
        assert_eq!(plan.injections[0].extension, id);
        assert_eq!(plan.injections[0].scripts[0].source, "A");
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn pages_outside_the_patterns_get_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        install(&mut registry, directory.path(), &manifest(SCRIPT), true);
        for url in [
            "http://localhost/",
            "https://127.0.0.1/",
            "http://example.com/",
            "about:blank",
        ] {
            assert!(
                plan(&registry, &document(url), RunAt::DocumentIdle)
                    .injections
                    .is_empty(),
                "{url}"
            );
        }
    }

    #[test]
    fn a_pattern_without_a_grant_gets_nothing() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("manifest.json"), manifest(SCRIPT)).unwrap();
        fs::write(directory.path().join("a.js"), "A").unwrap();
        let mut registry = Registry::default();
        let id = registry
            .install_unpacked(directory.path(), GrantPolicy::Nothing)
            .unwrap();
        registry.set_enabled(&id, true).unwrap();
        let plan = plan(
            &registry,
            &document("http://127.0.0.1/"),
            RunAt::DocumentIdle,
        );
        assert!(plan.injections.is_empty());
    }

    #[test]
    fn disabled_extensions_get_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let id = install(&mut registry, directory.path(), &manifest(SCRIPT), true);
        registry.set_enabled(&id, false).unwrap();
        assert!(
            plan(
                &registry,
                &document("http://127.0.0.1/"),
                RunAt::DocumentIdle
            )
            .injections
            .is_empty()
        );
    }

    #[test]
    fn an_injection_over_the_script_limit_is_reported_not_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let names = vec![r#""a.js""#; MAX_SCRIPTS_PER_INJECTION + 1].join(",");
        let entry = format!(r#"{{"matches":["http://127.0.0.1/*"],"js":[{names}]}}"#);
        install(&mut registry, directory.path(), &manifest(&entry), true);

        let plan = plan(
            &registry,
            &document("http://127.0.0.1/"),
            RunAt::DocumentIdle,
        );
        assert!(plan.injections.is_empty());
        assert!(matches!(
            plan.skipped[0].error,
            ExtensionError::TooManyScripts { .. }
        ));
    }

    #[test]
    fn private_windows_need_the_private_grant() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let id = install(&mut registry, directory.path(), &manifest(SCRIPT), true);
        let private = DocumentContext {
            is_private: true,
            ..document("http://127.0.0.1/")
        };
        assert!(
            plan(&registry, &private, RunAt::DocumentIdle)
                .injections
                .is_empty()
        );
        registry.set_private_browsing(&id, true).unwrap();
        assert_eq!(
            plan(&registry, &private, RunAt::DocumentIdle)
                .injections
                .len(),
            1
        );
    }

    #[test]
    fn run_at_and_frames_filter_scripts() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        install(
            &mut registry,
            directory.path(),
            &manifest(
                r#"{"matches":["http://127.0.0.1/*"],"js":["a.js"],"run_at":"document_start"},
                   {"matches":["http://127.0.0.1/*"],"js":["b.js"],"all_frames":true}"#,
            ),
            true,
        );
        let top = document("http://127.0.0.1/");
        let start = plan(&registry, &top, RunAt::DocumentStart);
        assert_eq!(start.injections[0].scripts.len(), 1);
        assert_eq!(start.injections[0].scripts[0].source, "A");
        let idle = plan(&registry, &top, RunAt::DocumentIdle);
        assert_eq!(idle.injections[0].scripts[0].source, "B");

        let frame = DocumentContext {
            is_top_frame: false,
            ..top
        };
        assert!(
            plan(&registry, &frame, RunAt::DocumentStart)
                .injections
                .is_empty()
        );
        assert_eq!(
            plan(&registry, &frame, RunAt::DocumentIdle)
                .injections
                .len(),
            1
        );
        assert!(
            plan(&registry, &frame, RunAt::DocumentEnd)
                .injections
                .is_empty()
        );
    }

    #[test]
    fn an_unreadable_script_is_reported_and_does_not_hide_other_extensions() {
        let broken = tempfile::tempdir().unwrap();
        let working = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let broken_id = install(&mut registry, broken.path(), &manifest(SCRIPT), true);
        install(&mut registry, working.path(), &manifest(SCRIPT), true);
        fs::remove_file(broken.path().join("a.js")).unwrap();

        let plan = plan(
            &registry,
            &document("http://127.0.0.1/"),
            RunAt::DocumentIdle,
        );
        assert_eq!(plan.injections.len(), 1);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].extension, broken_id);
    }

    #[test]
    fn plans_carry_the_generation_they_were_made_under() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        let id = install(&mut registry, directory.path(), &manifest(SCRIPT), true);
        let plan = plan(
            &registry,
            &document("http://127.0.0.1/"),
            RunAt::DocumentIdle,
        );
        let generation = plan.injections[0].generation;
        assert!(registry.is_current(&id, generation));
        registry.set_enabled(&id, false).unwrap();
        assert!(!registry.is_current(&id, generation));
    }
}
