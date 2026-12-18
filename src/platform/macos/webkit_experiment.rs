// SPDX-License-Identifier: GPL-3.0-only

//! Debug-only WebKit preview, isolated from ordinary Ladybird tabs.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use elaris_ui::raw_window_handle::RawWindowHandle;
use elaris_ui::{NativeSurface, Tx};
use objc2_05::rc::Retained;
use objc2_05::runtime::AnyObject;
use objc2_05::{class, msg_send, msg_send_id};
use objc2_app_kit_02::NSView;
use objc2_foundation_02::{NSPoint, NSRect, NSSize, NSString};

use crate::app::{AppState, PageNavigation};
use crate::browser::Error;
use crate::tab::TabId;

mod context;
mod keyboard;
mod navigation;
mod page_tools;
mod smoke;
mod underlay;

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

// An internal URL keeps Ladybird out of the tab. Only the opt-in tab claims this URL;
// other tabs (and production builds) still treat it as an unknown internal address.
const HOST_URL: &str = "elaris://webkit-preview";

pub(crate) use context::{Context, edit_from_menu};
pub(crate) use page_tools::{capture_page, show_source};

struct Experiment {
    owner: u64,
    tab: TabId,
    started: Instant,
    last_gate: Option<(bool, bool, bool)>,
    host: Option<Host>,
    pending_url: Option<String>,
    comparison_tab: Option<TabId>,
    comparison_reported: bool,
    context_generation: u64,
    smoke: Option<smoke::Probe>,
}

struct Host {
    container: Retained<NSView>,
    surface: NativeSurface,
    view: Retained<NSView>,
    radius: f64,
    frame: Option<NSRect>,
    mounted_at: Instant,
    loaded: bool,
    _keyboard: keyboard::Monitor,
    _policy: Retained<AnyObject>,
}

thread_local! {
    static EXPERIMENT: RefCell<Option<Experiment>> = const { RefCell::new(None) };
}

pub(crate) fn initial_state() -> AppState {
    let opt_in = std::env::var("ELARIS_WEBKIT_EXPERIMENT").as_deref() == Ok("1");
    let explicit_data = std::env::var_os("ELARIS_DATA_DIR")
        .is_some_and(|dir| std::path::Path::new(&dir).is_absolute());
    if !opt_in || !explicit_data {
        return AppState::default();
    }
    let mut state = AppState::new_window_with_url(HOST_URL);
    state.settings.address_bar = elaris_core::settings::AddressBarPosition::Sidebar;
    if let Some(tab) = state.browser.active_tab().map(crate::tab::Tab::id) {
        if let Some(tab) = state.browser.tab_mut(tab) {
            tab.title = "WebKit preview".into();
        }
        let pending_url = startup_url("ELARIS_WEBKIT_URL");
        let smoke = pending_url.as_ref().and_then(|first| {
            startup_url("ELARIS_WEBKIT_SMOKE_NEXT")
                .map(|next| smoke::Probe::new(first.clone(), next))
        });
        let comparison_tab = startup_url("ELARIS_WEBKIT_COMPARE_URL")
            .and_then(|url| state.browser.open_tab(&url).ok());
        if let Some(other) = comparison_tab {
            state.browser.place_split(other, 1);
            state.activate(tab);
        }
        eprintln!("ELARIS_WEBKIT_EXPERIMENT: selected the initial tab");
        EXPERIMENT.replace(Some(Experiment {
            owner: state.window_id,
            tab,
            started: Instant::now(),
            last_gate: None,
            host: None,
            pending_url,
            comparison_tab,
            comparison_reported: false,
            context_generation: 0,
            smoke,
        }));
    }
    state
}

/// The viewport uses this instead of drawing an ordinary internal page behind WebKit.
pub(crate) fn owns_tab(state: &AppState, tab: &crate::tab::Tab) -> bool {
    tab.url == HOST_URL
        && EXPERIMENT.with_borrow(|slot| {
            slot.as_ref()
                .is_some_and(|e| e.owner == state.window_id && e.tab == tab.id())
        })
}

fn startup_url(variable: &str) -> Option<String> {
    let input = std::env::var(variable).ok()?;
    if navigation::is_web_url(&input) {
        Some(input)
    } else {
        eprintln!("{variable} ignored: use an absolute HTTP(S) URL");
        None
    }
}

pub(crate) fn open(state: &AppState, url: &str) -> Option<Result<(), Error>> {
    if !state.browser.active_tab().is_some_and(|tab| owns_tab(state, tab)) {
        return None;
    }
    if !navigation::is_web_url(url) {
        return Some(Err(Error::Address("WebKit preview only loads HTTP(S) addresses")));
    }
    EXPERIMENT.with_borrow_mut(|slot| {
        if let Some(experiment) = slot.as_mut() {
            experiment.context_generation = experiment.context_generation.wrapping_add(1);
            if let Some(host) = &mut experiment.host {
                host.loaded = false;
                host.mounted_at = Instant::now();
                host.load_url(url);
            } else {
                experiment.pending_url = Some(url.to_owned());
            }
        }
    });
    Some(Ok(()))
}

pub(crate) fn navigate(state: &AppState, action: PageNavigation) -> bool {
    if !state.browser.active_tab().is_some_and(|tab| owns_tab(state, tab)) {
        return false;
    }
    EXPERIMENT.with_borrow_mut(|slot| {
        if let Some(experiment) = slot.as_mut() {
            experiment.context_generation = experiment.context_generation.wrapping_add(1);
            if let Some(host) = experiment.host.as_ref() {
                navigation::apply(&host.view, action);
            }
        }
    });
    true
}

fn selected(state: &AppState, tab: TabId) -> bool {
    !state.browser.private
        && state.toolbar_customize.is_none()
        && !state.compact_toolbar()
        && state.split_preview.is_none()
        && state.browser.fullscreen_tab().is_none()
        && state.browser.peek.is_none()
        && state.browser.visible_tabs().contains(&Some(tab))
        && state.browser.tab(tab).is_some_and(|tab| tab.url == HOST_URL)
}

pub(crate) fn surface_for_tab(state: &AppState, tab: &crate::tab::Tab) -> Option<NativeSurface> {
    if !owns_tab(state, tab) {
        return None;
    }
    EXPERIMENT.with_borrow(|slot| {
        let slot = slot.as_ref()?;
        let host = slot.host.as_ref()?;
        host.frame.map(|_| host.surface.clone())
    })
}

pub(crate) fn poll(state: &mut AppState, tx: &mut Tx) -> bool {
    let changed = synchronize(state, tx);
    let command = EXPERIMENT.with_borrow_mut(|slot| {
        let experiment = slot.as_mut().filter(|experiment| experiment.owner == state.window_id)?;
        let tab = state.browser.active_tab().filter(|tab| tab.id() == experiment.tab)?;
        let host = experiment.host.as_ref().filter(|host| host.frame.is_some())?;
        let frame = host.frame?;
        let ready = host.surface.native_input_allows([
            state.split_rect[0] + frame.size.width as f32 * 0.5,
            state.split_rect[1] + frame.size.height as f32 * 0.5,
        ]);
        experiment.smoke.as_mut()?.next(tab, state.omnibox.open, ready)
    });
    if let Some(command) = command {
        command.run(state);
    }
    changed
}

fn synchronize(state: &mut AppState, tx: &mut Tx) -> bool {
    EXPERIMENT.with_borrow_mut(|slot| {
        let Some(experiment) = slot.as_mut().filter(|e| e.owner == state.window_id) else {
            return false;
        };
        if !state.browser.tab(experiment.tab).is_some_and(|tab| tab.url == HOST_URL) {
            if let Some(host) = experiment.host.take() {
                host.remove();
            }
            *slot = None;
            return false;
        }
        let selected = selected(state, experiment.tab);
        let rect = state.browser.displayed_split().and_then(|split| {
            let side = split.panes().iter().position(|id| *id == Some(experiment.tab))?;
            Some(split.pane_rect(state.split_rect, side))
        }).unwrap_or(state.split_rect);
        let mut changed = experiment.host.as_ref().is_some_and(|host| {
            let tab = state.browser.tab_mut(experiment.tab).expect("preview tab exists");
            navigation::sync(&host.view, tab)
        });
        let laid_out = rect.iter().all(|v| v.is_finite()) && rect[2] > 0.0 && rect[3] > 0.0;
        let window = crate::app::native_window(state.window_id);
        let gate = (selected, laid_out, window.is_some());
        if experiment.host.is_none() && experiment.last_gate != Some(gate) {
            experiment.last_gate = Some(gate);
            eprintln!(
                "ELARIS_WEBKIT_EXPERIMENT: selected={}, layout={}, window={}",
                gate.0, gate.1, gate.2
            );
        }
        if experiment.host.is_none() && experiment.started.elapsed() < Duration::from_secs(20) {
            tx.wake_after(Duration::from_millis(100));
        }
        let Some(window) = window.filter(|_| selected && laid_out) else {
            if let Some(host) = experiment.host.as_mut() {
                changed |= host.frame.is_some();
                host.hide();
            }
            return changed;
        };
        let _ = window.with_raw_handle(|handle| {
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return;
            };
            // SAFETY: poll runs on the main thread and the window handle owns this live view.
            let parent = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
            let [x, y, w, h] = rect.map(f64::from);
            let bounds = parent.bounds();
            let y = if parent.isFlipped() {
                y
            } else {
                bounds.size.height - y - h
            };
            let frame = NSRect::new(
                NSPoint::new(bounds.origin.x + x, bounds.origin.y + y),
                NSSize::new(w, h),
            );
            let radius = f64::from(state.page_radius()).clamp(0.0, w.min(h) / 2.0);
            if experiment.host.is_none() {
                experiment.host = Host::mount(
                    parent,
                    frame,
                    radius,
                    experiment.owner,
                    experiment.pending_url.as_deref(),
                );
            }
            if let Some(host) = experiment.host.as_mut() {
                changed |= host.frame.is_none();
                host.show(frame, radius);
                if state.omnibox.open || state.tab_switcher.is_some() {
                    keyboard::return_focus(&host.container);
                }
                // Native link clicks and load completion don't wake the UI runtime.
                tx.wake_after(Duration::from_millis(if !host.loaded
                    && host.mounted_at.elapsed() < Duration::from_secs(15)
                {
                    100
                } else {
                    250
                }));
            }
        });
        if !experiment.comparison_reported
            && let Some(other) = experiment.comparison_tab
            && state.browser.visible_tabs().contains(&Some(other))
            && state.browser.tab(other).is_some_and(|tab| tab.surface.frames() > 0)
            && experiment.host.as_ref().is_some_and(|host| host.loaded)
        {
            experiment.comparison_reported = true;
            eprintln!("ELARIS_WEBKIT_EXPERIMENT: Ladybird and WebKit both presented a split pane");
        }
        changed
    })
}

pub(crate) fn close(owner: u64) {
    EXPERIMENT.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|e| e.owner == owner)
            && let Some(host) = slot.take().and_then(|e| e.host)
        {
            host.remove();
        }
    });
}

impl Host {
    fn mount(
        parent: &NSView,
        frame: NSRect,
        radius: f64,
        owner: u64,
        url: Option<&str>,
    ) -> Option<Self> {
        // SAFETY: WKWebView is an NSView. All messages run on AppKit's main thread.
        unsafe {
            let config: Retained<AnyObject> = msg_send_id![class!(WKWebViewConfiguration), new];
            let store: Retained<AnyObject> =
                msg_send_id![class!(WKWebsiteDataStore), nonPersistentDataStore];
            let _: () = msg_send![&*config, setWebsiteDataStore: &*store];
            // Clip the entire native subtree without changing WebKit's own layer setup.
            let container_class = underlay::container_class()?;
            let allocated = msg_send_id![container_class, alloc];
            let container: Retained<NSView> = msg_send_id![allocated, initWithFrame: frame];
            let _: () = msg_send![&*container, setWantsLayer: true];
            let layer: Option<Retained<AnyObject>> = msg_send_id![&*container, layer];
            let layer = layer?;
            let _: () = msg_send![&*layer, setMasksToBounds: true];
            let _: () = msg_send![&*layer, setCornerRadius: radius];
            // Between Rune's material host (0) and Metal (1). Native popovers
            // keep their existing front layers above Metal.
            let _: () = msg_send![&*layer, setZPosition: 0.5f64];
            let surface = underlay::make_surface()?;
            let masked: bool = msg_send![&*layer, masksToBounds];
            let actual_radius: f64 = msg_send![&*layer, cornerRadius];
            if !masked || actual_radius != radius {
                return None;
            }
            eprintln!("ELARIS_WEBKIT_EXPERIMENT: native viewport clip radius={radius}");

            let allocated = msg_send_id![class!(WKWebView), alloc];
            let viewport = container.bounds();
            let view: Option<Retained<NSView>> =
                msg_send_id![allocated, initWithFrame: viewport, configuration: &*config];
            let view = view?;
            let keyboard = keyboard::Monitor::install(owner)?;
            let policy = navigation::install_policy(&view)?;
            let _: () = msg_send![&*container, addSubview: &*view];
            let _: () = msg_send![
                parent, addSubview: &*container, positioned: -1isize,
                relativeTo: std::ptr::null::<NSView>()
            ];
            if let Some(url) = url {
                navigation::load(&view, url);
            } else {
                let html = NSString::from_str(include_str!("webkit_fixture.html"));
                let _: *mut AnyObject = msg_send![
                    &*view, loadHTMLString: &*html, baseURL: std::ptr::null::<AnyObject>()
                ];
            }
            eprintln!("ELARIS_WEBKIT_EXPERIMENT: WKWebView attached to native parent");
            Some(Self {
                container,
                surface,
                view,
                radius,
                frame: Some(frame),
                mounted_at: Instant::now(),
                loaded: false,
                _keyboard: keyboard,
                _policy: policy,
            })
        }
    }

    fn load_url(&self, url: &str) {
        navigation::load(&self.view, url);
    }

    fn remove(self) {
        keyboard::return_focus(&self.container);
        // SAFETY: the retained view is removed on AppKit's main thread.
        unsafe {
            let _: () = msg_send![&*self.container, removeFromSuperview];
        }
    }

    fn hide(&mut self) {
        if self.frame.take().is_some() {
            self.surface.update_native_input(None, Vec::new());
            keyboard::return_focus(&self.container);
            // SAFETY: main-thread call on the retained view.
            unsafe {
                let _: () = msg_send![&*self.container, setHidden: true];
            }
        }
    }

    fn show(&mut self, frame: NSRect, radius: f64) {
        // SAFETY: main-thread calls on the retained WKWebView.
        unsafe {
            if self.radius != radius {
                let layer: Option<Retained<AnyObject>> = msg_send_id![&*self.container, layer];
                if let Some(layer) = layer {
                    let _: () = msg_send![&*layer, setCornerRadius: radius];
                    self.radius = radius;
                }
            }
            if self.frame != Some(frame) {
                let _: () = msg_send![&*self.container, setFrame: frame];
                let _: () = msg_send![&*self.view, setFrame: self.container.bounds()];
                let _: () = msg_send![&*self.container, setHidden: false];
                self.frame = Some(frame);
            }
            if !self.loaded {
                let title: Option<Retained<NSString>> = msg_send_id![&*self.view, title];
                if let Some(title) = title.map(|value| value.to_string()).filter(|value| !value.is_empty()) {
                    self.loaded = true;
                    if title == "WebKit inside Elaris" {
                        eprintln!("ELARIS_WEBKIT_EXPERIMENT: mounted and loaded fixture");
                    } else {
                        eprintln!("ELARIS_WEBKIT_EXPERIMENT: mounted and loaded web page");
                    }
                }
            }
        }
    }
}
