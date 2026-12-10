// SPDX-License-Identifier: GPL-3.0-only

//! The engine thread's side of experimental WebExtensions: load what the profile has, start the background workers,
//! run content scripts in each document, answer the extensions' calls, and tidy up when a view or an extension goes.
//!
//! Off unless `ELARIS_EXPERIMENTAL_EXTENSIONS` is set. The registry, grants and storage are `elaris-extensions`'; this
//! only connects them to Ladybird's views, which are the engine thread's to touch.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use elaris::ladybird::extensions::{LadybirdEngine, Views, provide_resource};
use elaris::ladybird::{Ladybird, WebView};
use elaris_extensions::{
    Controller, DocumentContext, DocumentId, GrantPolicy, Registry, Storage, UiLocale,
};
use elaris_webext_manifest::{ExtensionId, RunAt};
use url::Url;

use super::{Runtime, View};
use crate::browser_extensions::state::ExtensionEntry;
use crate::browser_extensions::state::ProcessHost;
use crate::tab::TabId;

/// Where the profile keeps the installed extensions and what they stored.
fn registry_file(profile: &Path) -> PathBuf {
    profile.join("extensions.json")
}

fn storage_directory(profile: &Path) -> PathBuf {
    profile.join("extension-storage")
}

/// Directories of unpacked extensions to install at startup, for development: the platform's path-list separator
/// divides them. There is no install UI yet.
fn development_directories() -> Vec<PathBuf> {
    std::env::var_os("ELARIS_EXTENSION_DIRS")
        .map(|list| std::env::split_paths(&list).collect())
        .unwrap_or_default()
}

pub(super) struct Host {
    controller: Rc<RefCell<Controller>>,
    registry_file: PathBuf,
    /// The address each view last committed, which is the page a content script runs in.
    committed: HashMap<TabId, String>,
}

/// The views as the extension adapter looks them up: by the number the browser gave the tab.
struct TabViews<'a>(&'a HashMap<TabId, View>);

impl Views for TabViews<'_> {
    fn view(&self, id: u64) -> Option<&WebView> {
        self.0.get(&TabId::from_raw(id)).map(|view| &view.view)
    }
}

impl Host {
    /// Loads the profile's extensions and starts their workers. `None` when extensions are off or cannot start; the
    /// browser carries on without them either way.
    pub(super) fn start(ladybird: &mut Ladybird, profile: &Path) -> Option<Self> {
        if !crate::browser_extensions::enabled() {
            return None;
        }
        match Self::load(ladybird, profile) {
            Ok(host) => Some(host),
            Err(error) => {
                eprintln!("Elaris: extensions did not start: {error}");
                None
            }
        }
    }

    fn load(ladybird: &mut Ladybird, profile: &Path) -> Result<Self, String> {
        let file = registry_file(profile);
        let (registry, failures) =
            Registry::restore_for(&file, UiLocale::default()).map_err(|error| error.to_string())?;
        for failure in failures {
            eprintln!("Elaris: extension not restored: {failure:?}");
        }
        let mut controller = Controller::new(registry)
            .with_storage(Storage::new(storage_directory(profile)))
            .with_browser_host();
        for directory in development_directories() {
            match controller.install_unpacked(&directory, GrantPolicy::Requested) {
                Ok(id) => {
                    if let Err(error) = controller.enable(&id) {
                        eprintln!("Elaris: could not enable {}: {error}", directory.display());
                    }
                }
                Err(error) => {
                    eprintln!("Elaris: could not install {}: {error}", directory.display())
                }
            }
        }
        let controller = Rc::new(RefCell::new(controller));

        let entries = controller
            .borrow()
            .registry()
            .enabled()
            .map(|extension| {
                let id = extension.id().as_str();
                let page_url = |path: &elaris_webext_manifest::ResourcePath| {
                    format!("chrome-extension://{id}/{path}")
                };
                let icon = extension
                    .manifest()
                    .action
                    .as_ref()
                    .and_then(|action| best_icon(&action.icons))
                    .or_else(|| best_icon(&extension.manifest().icons));
                let icon_data = icon
                    .and_then(|path| extension.package().read(path).ok())
                    .map(Arc::<[u8]>::from);
                ExtensionEntry {
                    id: id.to_owned(),
                    generation: extension.generation().get(),
                    name: extension.manifest().name.clone(),
                    action_title: extension
                        .manifest()
                        .action
                        .as_ref()
                        .and_then(|action| action.title.clone()),
                    popup: extension
                        .manifest()
                        .action
                        .as_ref()
                        .and_then(|action| action.popup.as_ref())
                        .map(page_url),
                    options: extension.manifest().options_page.as_ref().map(page_url),
                    private_allowed: extension.grants().allows_private_browsing(),
                    icon: icon.map(ToString::to_string),
                    icon_data,
                }
            })
            .collect();
        crate::browser_extensions::state::set_extensions(entries);
        crate::browser_extensions::action::reset(&crate::browser_extensions::state::extensions());

        let serving = Rc::clone(&controller);
        ladybird.set_extension_resource_provider(move |ask| {
            provide_resource(serving.borrow().registry(), ask)
        })?;
        let answering = Rc::clone(&controller);
        ladybird.set_extension_storage_handler(move |extension, request| {
            let mut host = ProcessHost {
                next_tab_id: || TabId::next().raw(),
            };
            let is_action = serde_json::from_str::<serde_json::Value>(request).is_ok_and(|value| {
                value.get("api").and_then(serde_json::Value::as_str) == Some("action")
            });
            Some(if is_action {
                let icon_request = crate::browser_extensions::action::icon_resource(request);
                let icon = icon_request.as_ref().and_then(|(path, tab)| {
                    let id = ExtensionId::parse(extension).ok()?;
                    let bytes = answering
                        .borrow()
                        .registry()
                        .get(&id)?
                        .package()
                        .read(path)
                        .ok()?;
                    Some((*tab, Arc::<[u8]>::from(bytes)))
                });
                if icon_request.is_some() && icon.is_none() {
                    serde_json::json!({"error":"Could not read the action icon resource."})
                        .to_string()
                } else {
                    let response = crate::browser_extensions::action::handle(extension, request);
                    if serde_json::from_str::<serde_json::Value>(&response)
                        .is_ok_and(|value| value.get("ok").is_some())
                        && let Some((tab, bytes)) = icon
                    {
                        crate::browser_extensions::action::set_icon_data(extension, tab, bytes);
                        crate::engine::wake_all_windows();
                    }
                    response
                }
            } else {
                answering.borrow().answer(&mut host, extension, request)
            })
        })?;

        let host = Self {
            controller,
            registry_file: file,
            committed: HashMap::new(),
        };
        host.save();
        // No views yet: workers need none.
        let views: HashMap<u64, WebView> = HashMap::new();
        let ids: Vec<ExtensionId> = host
            .controller
            .borrow()
            .registry()
            .enabled()
            .map(|extension| extension.id().clone())
            .collect();
        for id in ids {
            let mut engine = LadybirdEngine {
                browser: ladybird,
                views: &views,
            };
            if let Err(error) = host.controller.borrow().start_background(&mut engine, &id) {
                eprintln!("Elaris: extension {id} did not start: {error}");
            }
        }
        Ok(host)
    }

    fn save(&self) {
        if let Err(error) = self
            .controller
            .borrow()
            .registry()
            .save(&self.registry_file)
        {
            eprintln!("Elaris: could not save the extensions: {error}");
        }
    }

    /// Handles a toolbar activation. The command originates in browser UI; tab identity, private access and grants are
    /// checked again here before an event can reach the extension's worker.
    pub(super) fn action_click(
        &mut self,
        ladybird: &mut Ladybird,
        extension: &str,
        tab: u64,
        dispatch: bool,
    ) -> Result<(), String> {
        if !crate::browser_extensions::action::is_enabled(extension, Some(tab)) {
            return Err("The extension action is disabled or unavailable for this tab.".into());
        }
        let mut browser_host = ProcessHost {
            next_tab_id: || TabId::next().raw(),
        };
        let details =
            self.controller
                .borrow()
                .action_tab_json(&mut browser_host, extension, tab)?;
        if dispatch {
            let views = HashMap::new();
            let mut engine = LadybirdEngine {
                browser: ladybird,
                views: &views,
            };
            if !self
                .controller
                .borrow()
                .dispatch_action_clicked(&mut engine, extension, details)
            {
                return Err("The extension worker did not accept the action click.".into());
            }
        }
        Ok(())
    }

    pub(super) fn browser_event(
        &mut self,
        ladybird: &mut Ladybird,
        event: &elaris_extensions::browser::BrowserEvent,
    ) {
        let mut browser_host = ProcessHost {
            next_tab_id: || TabId::next().raw(),
        };
        let views = HashMap::new();
        let mut engine = LadybirdEngine {
            browser: ladybird,
            views: &views,
        };
        self.controller
            .borrow()
            .dispatch_browser_event(&mut engine, &mut browser_host, event);
    }
}

fn best_icon(
    icons: &std::collections::BTreeMap<u32, elaris_webext_manifest::ResourcePath>,
) -> Option<&elaris_webext_manifest::ResourcePath> {
    icons
        .range(32..)
        .next()
        .or_else(|| icons.iter().next_back())
        .map(|(_, path)| path)
}

impl Runtime {
    /// A view committed `url`: remembered for the content scripts that run when the page finishes loading, and
    /// `activeTab` grants for another origin end.
    pub(super) fn extensions_committed(&mut self, tab: TabId, url: &str) {
        let Some(host) = &mut self.extensions else {
            return;
        };
        host.committed.insert(tab, url.to_owned());
        if let Ok(parsed) = Url::parse(url) {
            host.controller
                .borrow()
                .tab_committed(tab.raw(), Some(&parsed));
        }
    }

    /// A view finished loading: content scripts that match the document run in it.
    pub(super) fn extensions_document_loaded(&mut self, tab: TabId) {
        let Some(host) = &self.extensions else {
            return;
        };
        let Some(view) = self.views.get(&tab) else {
            return;
        };
        let Some(url) = host
            .committed
            .get(&tab)
            .and_then(|url| Url::parse(url).ok())
        else {
            return;
        };
        let Ok((namespace, local)) = view.view.document_id() else {
            return;
        };
        let document = DocumentContext {
            id: DocumentId { namespace, local },
            url,
            is_private: view.private,
            is_top_frame: true,
        };
        let mut engine = LadybirdEngine {
            browser: &mut self.ladybird,
            views: &TabViews(&self.views),
        };
        for skipped in host.controller.borrow().document_reached(
            &mut engine,
            tab.raw(),
            &document,
            RunAt::DocumentIdle,
        ) {
            eprintln!(
                "Elaris: extension {} could not run: {}",
                skipped.extension, skipped.error
            );
        }
    }

    /// A view closed.
    pub(super) fn extensions_view_closed(&mut self, tab: TabId) {
        if let Some(host) = &mut self.extensions {
            host.committed.remove(&tab);
            host.controller.borrow().tab_committed(tab.raw(), None);
        }
    }

    /// `chrome.runtime.reload()`: the extension goes down and comes back under a new generation, so nothing of the old
    /// one (its worker, its dynamic host, its grants of the moment) carries over.
    pub(super) fn extensions_reload(&mut self, extension: &str) {
        let Some(host) = &self.extensions else {
            return;
        };
        let Ok(id) = ExtensionId::parse(extension) else {
            return;
        };
        let views = TabViews(&self.views);
        let mut engine = LadybirdEngine {
            browser: &mut self.ladybird,
            views: &views,
        };
        let result = {
            let mut controller = host.controller.borrow_mut();
            controller
                .disable(&mut engine, &id)
                .and_then(|()| controller.enable(&id))
        };
        match result {
            Ok(()) => {
                if let Err(error) = host.controller.borrow().start_background(&mut engine, &id) {
                    eprintln!("Elaris: extension {id} did not restart: {error}");
                }
            }
            Err(error) => eprintln!("Elaris: extension {id} did not reload: {error}"),
        }
        host.save();
    }
}
