// SPDX-License-Identifier: GPL-3.0-only

//! The toolbar above the sidebar and page: the sidebar toggle, navigation buttons, and platform
//! window controls. On Linux the window controls appear when the pointer reaches the top edge.

use crate::ui::components::menu::{Menu, MenuItem, context_menu};
#[cfg(elaris_ui = "linux")]
use elaris_ui::Transition;
#[cfg(elaris_ui = "linux")]
use elaris_ui::tok::motion;
use elaris_ui::{Cx, El, Icon, SurfaceFit, el, icon, row, spacer, text};

use crate::app::AppState;
use crate::browser::Browser;
use crate::engine::ViewCommand;
use crate::tab::TabId;
use crate::ui::components::controls::{icon_button, icon_button_frame};
use crate::ui::icons;
use crate::ui::theme::{self, Theme};
use crate::ui::toolbar::{self, Bar};
use elaris_core::settings::{ToolbarArea, ToolbarItem};

mod reload;
mod zoom;

pub(crate) use zoom::settle_zoom_chip;
pub(in crate::ui) use zoom::zoom_indicator;

/// What a navigation button does to the active tab.
type Navigate = fn(&mut Browser, TabId);

/// `overlays` and `reduced` serve the address bar, when the toolbar holds it.
pub(crate) fn view(
    state: &AppState,
    theme: &Theme,
    cx: &mut Cx<AppState>,
    overlays: &mut Vec<El>,
    reduced: bool,
) -> El {
    #[cfg(elaris_ui = "linux")]
    {
        // The toggle and navigation stay available when the system frame disables hover reveal.
        // Revealing the row only adds Elaris's window controls.
        let visible = header_revealed(state);
        let header = header_content(state, theme, cx, visible, overlays, reduced);
        if visible {
            header.on_hover_change(|state: &mut AppState, inside, tx| {
                if state.titlebar.set_toolbar_hovered(inside) {
                    titlebar_visibility_changed(tx);
                }
            })
        } else {
            header
        }
    }
    #[cfg(not(elaris_ui = "linux"))]
    {
        header_content(state, theme, cx, false, overlays, reduced)
    }
}

/// Whether the window draws the toolbar row: not while the hidden sidebar took it along, unless
/// the Linux top edge reveals it.
pub(crate) fn shown(state: &AppState) -> bool {
    #[cfg(elaris_ui = "linux")]
    {
        !state.toolbar_hidden() || header_revealed(state)
    }
    #[cfg(not(elaris_ui = "linux"))]
    {
        !state.toolbar_hidden()
    }
}

/// The toolbar's buttons atop the floating sidebar, while the hidden sidebar took the toolbar along.
/// `layer` holds the bookmarks menu.
pub(in crate::ui) fn peek_row(
    state: &AppState,
    theme: &Theme,
    titlebar_inset: f32,
    layer: &mut Vec<El>,
) -> El {
    let mut lead = row()
        .w_full()
        .h_full()
        .gap(theme::NAV_GAP)
        .center_y()
        .pr(theme::SIDEBAR_PADDING);
    #[cfg(not(elaris_ui = "linux"))]
    {
        if state.sidebar_on_right() {
            lead = lead.pl(theme::SIDEBAR_PADDING + theme::ICON_BUTTON_INSET);
        } else {
            lead = lead.child(window_controls(titlebar_inset, theme));
        }
    }
    #[cfg(elaris_ui = "linux")]
    {
        let _ = titlebar_inset;
        lead = lead.pl(theme::SIDEBAR_PADDING + theme::ICON_BUTTON_INSET);
    }
    // The bottom row floats in as well, so the toggle may sit there.
    if !state.settings.toolbar.contains(ToolbarItem::SidebarToggle) {
        lead = with_toggle(lead, state, theme);
    }
    lead = lead.children(start_area(state, theme, layer).map(measured));
    row()
        .key("sidebar-peek-header")
        .w_full()
        .h(theme::HEADER_HEIGHT)
        .center_y()
        .window_drag()
        .child(lead)
}

/// Leads a hidden sidebar's row with the toggle its toolbar lacks.
fn with_toggle(lead: El, state: &AppState, theme: &Theme) -> El {
    lead.child(toggle_button(state, theme))
        .child(el().w(theme::HEADER_GROUP_GAP - theme::NAV_GAP))
}

/// Whether the toolbar row spans the window rather than sitting over the sidebar. On macOS a
/// right-hand sidebar leaves the window controls over the page, so the row spans the window as it
/// does with the sidebar hidden. On Linux the row sits over the sidebar on either side, unless it
/// holds the address bar.
fn spans_window(state: &AppState) -> bool {
    state.sidebar.collapsed
        || (state.sidebar_on_right() && (!cfg!(elaris_ui = "linux") || state.toolbar_address_bar()))
}

/// Whether the start area shares the sidebar's width, docked or floating.
pub(in crate::ui) fn start_in_sidebar(state: &AppState) -> bool {
    !spans_window(state) || state.toolbar_hidden()
}

pub(in crate::ui) fn toggle_button(state: &AppState, theme: &Theme) -> El {
    let label = if state.sidebar.collapsed {
        "Show sidebar"
    } else {
        "Hide sidebar"
    };
    icon_button(
        "toggle-sidebar",
        label,
        &icons::SIDEBAR,
        theme::ICON_BUTTON,
        theme,
    )
    .shortcut_hint("cmd+s")
    .on_press_tx(super::toggle)
}

/// Whether the Linux row shows its window controls and holds the page below it: always with the
/// sidebar closed, otherwise while the pointer is at the top edge or in the row. With a system
/// frame, only while the row sits over the page: the sidebar closed, or the row holding the
/// address bar. An open sidebar on either side holds the row itself.
#[cfg(elaris_ui = "linux")]
pub(crate) fn header_revealed(state: &AppState) -> bool {
    header_revealed_with_decorations(state, crate::app::LinuxDecorations::current())
}

#[cfg(elaris_ui = "linux")]
fn header_revealed_with_decorations(
    state: &AppState,
    decorations: crate::app::LinuxDecorations,
) -> bool {
    let collapsed = state.sidebar.collapsed && !state.toolbar_hidden();
    if decorations == crate::app::LinuxDecorations::System {
        return collapsed || state.toolbar_address_bar();
    }
    collapsed
        || state.toolbar_address_bar()
        || state.titlebar.is_visible()
        || state.zoom_menu.is_some()
}

#[cfg(all(test, elaris_ui = "linux"))]
mod tests {
    use super::header_revealed_with_decorations;
    use crate::app::{AppState, LinuxDecorations};
    use elaris_core::settings::{AddressBarPosition, SidebarSide};

    #[test]
    fn system_frame_reserves_toolbar_row_only_for_collapsed_sidebar() {
        let mut state = AppState::new(None);
        state.settings.address_bar = AddressBarPosition::Sidebar;
        state.settings.sidebar_side = SidebarSide::Left;
        // With the toolbar kept, hiding the sidebar leaves its row.
        state.settings.collapsed_toolbar = true;
        assert!(!header_revealed_with_decorations(
            &state,
            LinuxDecorations::System
        ));

        state.sidebar.collapsed = true;
        assert!(header_revealed_with_decorations(
            &state,
            LinuxDecorations::System
        ));

        state.sidebar.collapsed = false;
        state.settings.sidebar_side = SidebarSide::Right;
        assert!(!header_revealed_with_decorations(
            &state,
            LinuxDecorations::System
        ));
    }
}

/// Observe the window's top edge without putting a hit target above page controls.
#[cfg(elaris_ui = "linux")]
pub(crate) fn observe_top_edge(window: El) -> El {
    window
        .on_pointer_move_local(|state: &mut AppState, point, tx| {
            let in_reveal_strip = (0.0..theme::TITLEBAR_HOT_ZONE).contains(&point.y);
            update_top_hover(state, in_reveal_strip, tx);
        })
        .on_hover_change(|state: &mut AppState, inside, tx| {
            if inside {
                tx.live_only();
            } else {
                update_top_hover(state, false, tx);
            }
        })
}

#[cfg(elaris_ui = "linux")]
fn update_top_hover(state: &mut AppState, hovered: bool, tx: &mut elaris_ui::Tx) {
    if state.titlebar.set_top_hovered(hovered) {
        titlebar_visibility_changed(tx);
    } else {
        tx.live_only();
    }
}

#[cfg(elaris_ui = "linux")]
fn titlebar_visibility_changed(tx: &mut elaris_ui::Tx) {
    tx.animated();
    tx.motion(theme::TITLEBAR_REVEAL);
}

/// `revealed` spans the row across the window and adds the Linux window controls. With the
/// address bar in the toolbar, the row always spans the window and the bar fills it past the
/// navigation buttons.
fn header_content(
    state: &AppState,
    theme: &Theme,
    cx: &mut Cx<AppState>,
    revealed: bool,
    overlays: &mut Vec<El>,
    reduced: bool,
) -> El {
    let collapsed = state.sidebar.collapsed;
    // The toggle and navigation keep their place whether or not the Linux window controls show:
    // with the sidebar open they span its width, and the controls take the rest of the row.
    let mut lead = row()
        .key("header-lead")
        .h_full()
        .gap(theme::NAV_GAP)
        .center_y();
    #[cfg(not(elaris_ui = "linux"))]
    {
        lead = lead.child(window_controls(cx.titlebar_inset(), theme));
    }
    #[cfg(elaris_ui = "linux")]
    {
        lead = lead.pl(theme::SIDEBAR_PADDING + theme::ICON_BUTTON_INSET);
    }
    // A hidden sidebar always leaves its toggle here, wherever the toolbar keeps it.
    if collapsed
        && !state
            .settings
            .toolbar
            .area(ToolbarArea::Start)
            .contains(&ToolbarItem::SidebarToggle)
    {
        lead = with_toggle(lead, state, theme);
    }
    if state.browser.private {
        lead = lead.child(
            text("Private")
                .key("private-window")
                .font(elaris_ui::tok::type_::LABEL)
                .color(theme.accent)
                .label("Private window"),
        );
    }
    let right = state.sidebar_on_right();
    let spans_window = spans_window(state);
    if !spans_window {
        lead = lead
            .w(state.sidebar.width)
            .pr(super::trailing_padding(state) + theme::ICON_BUTTON_INSET);
    }
    let start = start_area(state, theme, overlays);
    lead = lead.children(if spans_window {
        start
    } else {
        start.map(measured)
    });
    if crate::browser_extensions::enabled()
        && !crate::browser_extensions::state::extensions().is_empty()
    {
        lead = lead.child(extension_menu(state, theme, overlays));
        lead = lead.children(pinned_extension_actions(state, theme, cx.env().scale));
    }

    let mut header = row()
        .key("header")
        .h(theme::HEADER_HEIGHT)
        .gap(theme::NAV_GAP)
        .center_y()
        .absolute(0.0, 0.0)
        .window_drag()
        .on_secondary_press(|state: &mut AppState, press, _| {
            state.open_context_menu(None, press);
        });
    if right && !spans_window {
        // Revealed, the row spans the window with the controls at its far end from the sidebar,
        // so the buttons over the sidebar stay put.
        if revealed {
            #[cfg(elaris_ui = "linux")]
            {
                header = header
                    .w_full()
                    .children(fading_window_controls(state, theme, cx));
            }
            return header.child(spacer()).child(lead);
        }
        let window_width = cx.layout_size("window").map_or(0.0, |size| size[0]);
        return header
            .absolute(window_width - state.sidebar.width, 0.0)
            .child(lead);
    }
    header = header.child(lead);
    if state.toolbar_address_bar() {
        header = header.w_full().pr(theme::SIDEBAR_PADDING).child(
            crate::ui::omnibox::address_bar(state, cx, theme, reduced, overlays)
                .min_w(theme::TOOLBAR_ADDRESS_MIN),
        );
    } else if spans_window || revealed {
        header = header.w_full().pr(theme::SIDEBAR_PADDING).child(spacer());
    }
    #[cfg(elaris_ui = "linux")]
    if revealed {
        header = header.children(fading_window_controls(state, theme, cx));
    }
    header
}

fn extension_menu(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) -> El {
    use elaris_ui::{Align, Side};

    let trigger = icon_button(
        "extensions",
        "Extensions",
        &icons::PAGE,
        theme::ICON_BUTTON,
        theme,
    )
    .on_screen_layout(|state: &mut AppState, rect| {
        crate::browser_extensions::popover::remember_menu_anchor(state.window_id, rect);
    })
    .on_press(|state: &mut AppState| {
        state.sidebar.extension_menu_open = !state.sidebar.extension_menu_open;
    });
    let mut menu = Menu::new("extensions")
        .trigger(trigger)
        .placement(Side::Bottom, Align::Start)
        .open(state.sidebar.extension_menu_open)
        .on_close(|state: &mut AppState| state.sidebar.extension_menu_open = false);
    for extension in crate::browser_extensions::state::extensions()
        .into_iter()
        .filter(|extension| !state.browser.private || extension.private_allowed)
    {
        let action = crate::browser_extensions::action::details(
            &extension.id,
            state.browser.active_tab().map(|tab| tab.id().raw()),
        );
        let title = action
            .as_ref()
            .and_then(|action| action.title.clone())
            .unwrap_or_else(|| extension.name.clone());
        let popup = action
            .as_ref()
            .and_then(|action| action.popup.clone())
            .unwrap_or_else(|| extension.popup.clone());
        let enabled = action
            .as_ref()
            .and_then(|action| action.enabled)
            .unwrap_or(true);
        let extension_id = extension.id.clone();
        let icon_data = action.and_then(|action| action.icon_data);
        menu = menu.item(
            MenuItem::new(title.clone())
                .lead(extension_icon(state, icon_data, theme::ICON, 2.0, theme))
                .disabled(!enabled || (popup.is_none() && state.browser.active_tab().is_none()))
                .on_select_tx(move |state: &mut AppState, _| {
                    if let Some(url) = popup.clone() {
                        if let Some((anchor, anchor_key)) =
                            crate::browser_extensions::popover::anchor_for(state.window_id, "*")
                        {
                            state.browser.extension_action_popup(
                                state.window_id,
                                &extension_id,
                                url,
                                anchor,
                                anchor_key,
                            );
                        }
                    } else {
                        state
                            .browser
                            .extension_action_click(state.window_id, &extension_id, true);
                    }
                    state.sidebar.extension_menu_open = false;
                }),
        );
        let id = extension.id.clone();
        let pinned = state
            .settings
            .pinned_extensions
            .iter()
            .any(|entry| entry == &id);
        menu = menu.item(
            MenuItem::new(if pinned {
                format!("Unpin {}", extension.name)
            } else {
                format!("Pin {} to toolbar", extension.name)
            })
            .checked(pinned)
            .on_select(move |state: &mut AppState| {
                if pinned {
                    state.unpin_extension(&id);
                } else {
                    state.pin_extension(&id);
                }
            }),
        );
        if let Some(url) = extension.options {
            menu = menu.item(
                MenuItem::new(format!("{} Options", extension.name)).on_select(
                    move |state: &mut AppState| {
                        let _ = state.browser.open_tab(&url);
                        state.sidebar.extension_menu_open = false;
                    },
                ),
            );
        }
    }
    menu.build(state, theme, overlays)
}

fn pinned_extension_actions(state: &AppState, theme: &Theme, scale: f32) -> Vec<El> {
    let entries = crate::browser_extensions::state::extensions();
    state
        .settings
        .pinned_extensions
        .iter()
        .filter_map(|id| entries.iter().find(|extension| &extension.id == id))
        .filter(|extension| !state.browser.private || extension.private_allowed)
        .map(|extension| {
            let action = crate::browser_extensions::action::details(
                &extension.id,
                state.browser.active_tab().map(|tab| tab.id().raw()),
            );
            let title = action
                .as_ref()
                .and_then(|action| action.title.clone())
                .unwrap_or_else(|| extension.name.clone());
            let popup = action
                .as_ref()
                .and_then(|action| action.popup.clone())
                .unwrap_or_else(|| extension.popup.clone());
            let badge = action
                .as_ref()
                .and_then(|action| action.badge_text.clone())
                .unwrap_or_default();
            let badge_background = action
                .as_ref()
                .and_then(|action| {
                    crate::browser_extensions::action::ui_color(
                        action.badge_background_color.as_ref(),
                    )
                })
                .unwrap_or_else(crate::browser_extensions::action::default_badge_background);
            let badge_foreground = action
                .as_ref()
                .and_then(|action| {
                    crate::browser_extensions::action::ui_color(action.badge_text_color.as_ref())
                })
                .unwrap_or(elaris_ui::Color::WHITE);
            let enabled = action
                .as_ref()
                .and_then(|action| action.enabled)
                .unwrap_or(true);
            let icon_data = action.and_then(|action| action.icon_data);
            let id = extension.id.clone();
            let key = format!("extension-action-{id}");
            let anchor_id = id.clone();
            let button = icon_button_frame(&key, &title, theme::ICON_BUTTON, theme)
                .child(extension_icon(state, icon_data, theme::ICON, scale, theme))
                .disabled(!enabled)
                .on_screen_layout(move |state: &mut AppState, rect| {
                    crate::browser_extensions::popover::remember_anchor(
                        state.window_id,
                        &anchor_id,
                        rect,
                    );
                })
                .on_press_tx(move |state: &mut AppState, _| {
                    if let Some(url) = popup.clone() {
                        if let Some((anchor, anchor_key)) =
                            crate::browser_extensions::popover::anchor_for(state.window_id, &id)
                        {
                            state.browser.extension_action_popup(
                                state.window_id,
                                &id,
                                url,
                                anchor,
                                anchor_key,
                            );
                        }
                    } else {
                        state
                            .browser
                            .extension_action_click(state.window_id, &id, true);
                    }
                });
            if badge.is_empty() {
                button
            } else {
                button.child(
                    el().key(format!("{key}-badge"))
                        .absolute(theme::ICON_BUTTON - 12.0, theme::ICON_BUTTON - 10.0)
                        .min_w(12.0)
                        .h(12.0)
                        .px(2.0)
                        .center()
                        .fill(badge_background)
                        .radius(6.0)
                        .child(
                            text(badge)
                                .font(elaris_ui::tok::type_::LABEL)
                                .color(badge_foreground),
                        ),
                )
            }
        })
        .collect()
}

fn extension_icon(
    state: &AppState,
    bytes: Option<std::sync::Arc<[u8]>>,
    size: f32,
    scale: f32,
    theme: &Theme,
) -> El {
    match bytes {
        Some(bytes) => {
            let image = state.images.load_scaled(bytes, size, scale);
            el().size(size, size)
                .pixels_fit(image.pixels(), SurfaceFit::Fit)
                .a11y_hidden()
        }
        None => icon(&icons::PAGE, size).color(theme.icon).a11y_hidden(),
    }
}

#[cfg(elaris_ui = "linux")]
fn fading_window_controls(state: &AppState, theme: &Theme, cx: &mut Cx<AppState>) -> Vec<El> {
    let fade = if cx.system_reduced_motion() || cx.is_reduced_motion() {
        Transition::none()
    } else {
        Transition::opacity().springs(motion::pair::SNAP)
    };
    linux_window_controls(state, theme)
        .into_iter()
        .map(|control| control.transition(fade))
        .collect()
}

/// Back, forward or reload. Other items draw nothing here.
pub(in crate::ui) fn navigation_button(state: &AppState, theme: &Theme, item: ToolbarItem) -> El {
    match item {
        ToolbarItem::Back => history_button(state, theme, -1),
        ToolbarItem::Forward => history_button(state, theme, 1),
        _ => reload::button(state, theme),
    }
}

fn start_area(state: &AppState, theme: &Theme, layer: &mut Vec<El>) -> Option<El> {
    toolbar::area(state, theme, ToolbarArea::Start, Bar::Vertical, layer)
}

/// The start area while it sits over the sidebar, sharing its width.
fn measured(start: El) -> El {
    toolbar::measure(start, ToolbarArea::Start)
}

/// Back for a negative `direction`, forward otherwise. Right-click lists that way's history.
fn history_button(state: &AppState, theme: &Theme, direction: i32) -> El {
    let tab = state.browser.active_tab();
    let (label, glyph, enabled, navigate, help): (_, _, _, Navigate, _) = if direction < 0 {
        (
            "Back",
            &icons::BACK,
            tab.is_some_and(|t| t.can_go_back),
            Browser::go_back,
            "Back (right-click for history)",
        )
    } else {
        (
            "Forward",
            &icons::FORWARD,
            tab.is_some_and(|t| t.can_go_forward),
            Browser::go_forward,
            "Forward (right-click for history)",
        )
    };
    let button = nav_button(label, glyph, enabled, navigate, theme);
    if !enabled {
        return button;
    }
    button
        .help(help)
        .on_secondary_press(move |state: &mut AppState, point, _| {
            let Some(id) = state.browser.active_tab().map(crate::tab::Tab::id) else {
                return;
            };
            state.dismiss_context_menu();
            state.zoom_menu = None;
            state.page_menu = Default::default();
            if let Some(tab) = state.browser.tab_mut(id) {
                tab.navigation_items.clear();
            }
            state.navigation_menu = Some((id, point));
            state
                .browser
                .send(id, ViewCommand::NavigationItems(direction));
        })
}

pub(in crate::ui) fn history_menu(
    state: &AppState,
    theme: &Theme,
    layer: &mut Vec<El>,
    window_height: f32,
) {
    let Some((id, point)) = state.navigation_menu else {
        return;
    };
    let Some(tab) = state.browser.active_tab().filter(|tab| tab.id() == id) else {
        return;
    };
    let mut menu = context_menu("navigation-history-menu", el(), Some(point), window_height)
        .on_close(|state: &mut AppState| state.navigation_menu = None);
    if tab.navigation_items.is_empty() {
        menu = menu.group_label("No history entries");
    }
    for entry in &tab.navigation_items {
        let step = entry.step;
        menu = menu.item(
            MenuItem::new(&entry.url).on_select(move |state: &mut AppState| {
                state.navigation_menu = None;
                if state.browser.active_tab().is_some_and(|tab| tab.id() == id) {
                    state.browser.traverse_to_step(id, step);
                }
            }),
        );
    }
    menu.build(state, theme, layer);
}

pub(in crate::ui) fn reload_menu(
    state: &AppState,
    theme: &Theme,
    layer: &mut Vec<El>,
    window_height: f32,
) {
    reload::menu(state, theme, layer, window_height);
}

#[cfg(elaris_ui = "linux")]
pub(in crate::ui) fn linux_window_controls(state: &AppState, theme: &Theme) -> Vec<El> {
    let mut controls = Vec::new();
    // The compositor owns the frame, or the window manager tiles it and wants no controls.
    if crate::app::LinuxDecorations::current() == crate::app::LinuxDecorations::System {
        return controls;
    }
    if state.titlebar.can_minimize() {
        controls.push(
            icon_button(
                "minimize-window",
                "Minimize window",
                &icons::MINIMIZE,
                theme::ICON_BUTTON,
                theme,
            )
            .on_press_tx_any(elaris_ui::Tx::minimize),
        );
    }
    controls.push(
        icon_button(
            "maximize-window",
            "Maximize or restore window",
            &icons::MAXIMIZE,
            theme::ICON_BUTTON,
            theme,
        )
        .on_press_tx_any(elaris_ui::Tx::toggle_maximized),
    );
    controls.push(
        icon_button(
            "close-window",
            "Close window",
            &icons::CLOSE,
            theme::ICON_BUTTON,
            theme,
        )
        .on_press_tx(AppState::request_window_close),
    );
    controls
}

/// Plain circles under the native window controls, which stay transparent until the pointer
/// reaches them (`platform::macos::titlebar`). `inset` is where the zoom button ends; with no controls
/// over the content, as in full screen, it is zero and nothing is drawn.
#[cfg(not(elaris_ui = "linux"))]
pub(in crate::ui) fn window_controls(inset: f32, theme: &Theme) -> El {
    let lights = theme::TrafficLights::current();
    let (size, gap, width) = (lights.size, lights.gap(), lights.width());
    let mut marks = row()
        .key("window-controls")
        .gap(gap)
        .pl((inset - width).max(0.0))
        .a11y_hidden();
    if inset > 0.0 {
        for _ in 0..3 {
            marks = marks.child(
                el().size(size, size)
                    .radius(size / 2.0)
                    .fill(theme.window_control),
            );
        }
    }
    marks
}

fn nav_button(
    label: &str,
    glyph: &'static Icon,
    enabled: bool,
    navigate: Navigate,
    theme: &Theme,
) -> El {
    let key = label.to_ascii_lowercase();
    if enabled {
        icon_button(&key, label, glyph, theme::ICON_BUTTON, theme)
            .on_press(move |state: &mut AppState| state.with_active_tab(navigate))
    } else {
        crate::ui::components::controls::icon_button_style(
            &key,
            label,
            glyph,
            theme::ICON_BUTTON,
            theme,
        )
        .disabled(true)
        .opacity(theme.disabled_opacity)
    }
}
