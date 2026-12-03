// SPDX-License-Identifier: GPL-3.0-only

//! The shared omnibox editor and results, hosted by the active tab layout.

use crate::ui::components::controls;
use crate::ui::components::frosted::Frosted;
use crate::ui::components::menu::{Menu, MenuItem};
use elaris_ui::tok::type_;
use elaris_ui::{
    Cx, El, MotionSource, ScrollSpec, SelectionStyle, Transition, Tx, col, el, icon, row, text,
    text_input,
};

use crate::app::{self, AppState};
use crate::omnibox::{Action, Glyph, Scope, Section, Suggestion};
use crate::ui::theme::{self, Theme};
use elaris_core::address::SearchEngine;

pub(crate) fn view(
    state: &AppState,
    cx: &mut Cx<AppState>,
    theme: &Theme,
    height: f32,
    reduced_motion: bool,
    overlays: &mut Vec<El>,
) -> Option<El> {
    if !state.omnibox.open {
        return None;
    }

    let suggestions = state.suggestions();
    let input = row()
        .key("omnibox-input-row")
        .w_full()
        .h(theme::OMNIBOX_INPUT_HEIGHT)
        .px(theme::ROW_PADDING)
        .gap(theme::ROW_GAP + 4.0)
        .center_y()
        .child(leading(state, theme, reduced_motion, overlays))
        .child(editor(state, &suggestions, theme));

    let bookmarks = state.omnibox.scope == Scope::Bookmarks;
    // Only something worth saying takes a line under the input; the keys speak for themselves.
    let status = match suggestions.len() {
        0 if bookmarks => Some("No matching bookmarks"),
        0 => state.address_error.as_deref(),
        _ => None,
    }
    .map(|message| {
        row()
            .key("omnibox-status")
            .w_full()
            .h(theme::OMNIBOX_ROW_HEIGHT)
            .px(theme::ROW_PADDING)
            .center_y()
            .child(text(message).font(type_::LABEL).color(theme.text_muted))
    });
    let available =
        (height - theme::OMNIBOX_TOP_OFFSET - theme::FIELD_PADDING).min(theme::OMNIBOX_MAX_HEIGHT);
    let results_limit = available - theme::OMNIBOX_INPUT_HEIGHT - 2.0 * theme::OMNIBOX_PADDING;
    let results = results(state, &suggestions, theme, results_limit);

    let native_glass = cfg!(elaris_ui = "macos")
        && theme::glass(&state.settings)
        && !cx.system_reduced_transparency();
    let panel = surface_with_glass(state, theme, "omnibox-panel", reduced_motion, native_glass)
        .preserve_focus_on_press(true)
        .modal_tx(true, |state: &mut AppState, tx| {
            state.omnibox.close();
            tx.focus(crate::ui::VIEWPORT, false);
        })
        .role("dialog")
        .label(if bookmarks {
            "Search bookmarks"
        } else {
            "Search and navigation"
        })
        .child(input)
        .child(results)
        .children(status);

    #[cfg(target_os = "macos")]
    let panel = if native_glass {
        cx.native_glass(
            "omnibox-panel",
            (state.chrome_radius() + theme::OMNIBOX_PADDING).round() as u32,
            panel,
        )
    } else {
        panel
    };
    Some(if native_glass {
        anchored_native_glass_scrim("omnibox-scrim", theme, panel)
    } else {
        scrim("omnibox-scrim", theme, panel)
    })
}

/// The floating glass panel the omnibox draws, shared by other window-wide panels such as
/// Downloads so they look and move alike.
pub(in crate::ui) fn surface(state: &AppState, theme: &Theme, key: &str, reduced: bool) -> El {
    surface_with_glass(state, theme, key, reduced, glass(state))
}

/// The shared panel surface with a caller-selected material path, used when system transparency
/// preferences require an opaque fallback even though the app's glass setting is enabled.
pub(in crate::ui) fn surface_with_glass(
    state: &AppState,
    theme: &Theme,
    key: &str,
    reduced: bool,
    glass: bool,
) -> El {
    let radius = state.chrome_radius() + theme::OMNIBOX_PADDING;
    col()
        .key(key)
        .w_full()
        .max_w(theme::OMNIBOX_WIDTH)
        .radius(radius)
        .continuous_corners()
        .padding(theme::OMNIBOX_PADDING)
        .fill(theme.overlay_panel)
        .liquid_glass(glass, theme.overlay_glass, theme::OMNIBOX_BACKDROP_BLUR)
        .border(theme::OMNIBOX_BORDER_WIDTH, theme.overlay_border)
        .shadow(
            theme::OMNIBOX_SHADOW_Y,
            theme::OMNIBOX_SHADOW_BLUR,
            theme.overlay_shadow,
        )
        .clip_rounded(radius)
        .token_motion(if reduced {
            elaris_ui::Spring::NONE
        } else {
            theme::OMNIBOX_MOTION
        })
        .transition(Transition::none())
        .diagnostic_animation_source(MotionSource::Panels)
}

/// The dimmed layer that anchors a [`surface`] near the top of the window.
pub(in crate::ui) fn scrim(key: &str, theme: &Theme, panel: El) -> El {
    scrim_with_vertical_alignment(key, theme, panel, false, 1.0)
}

/// The dimmed layer that centres a [`surface`] in the window.
pub(in crate::ui) fn centered_scrim(key: &str, theme: &Theme, panel: El) -> El {
    scrim_with_vertical_alignment(key, theme, panel, true, 1.0)
}

/// A less intrusive parent-pass scrim lets a native material sample the undimmed browser more
/// faithfully. Its full-window hit region is unchanged, so outside-click dismissal still works.
pub(in crate::ui) fn centered_native_glass_scrim(key: &str, theme: &Theme, panel: El) -> El {
    scrim_with_vertical_alignment(
        key,
        theme,
        panel,
        true,
        crate::ui::theme::NATIVE_GLASS_SCRIM_FACTOR,
    )
}

/// The Omnibox keeps its established top anchor while using the same subtle dismissal cue as
/// centered native-glass panels.
pub(in crate::ui) fn anchored_native_glass_scrim(key: &str, theme: &Theme, panel: El) -> El {
    scrim_with_vertical_alignment(
        key,
        theme,
        panel,
        false,
        crate::ui::theme::NATIVE_GLASS_SCRIM_FACTOR,
    )
}

fn scrim_with_vertical_alignment(
    key: &str,
    theme: &Theme,
    panel: El,
    centered: bool,
    dim_factor: f32,
) -> El {
    let mut scrim = col()
        .key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        // The macOS glass mirror is a separate window, so the native window cannot clip its
        // dimmer at the corners. Keep the overlay inside the same rounded window frame.
        .radius(theme::WINDOW_RADIUS)
        .continuous_corners()
        .clip_rounded(theme::WINDOW_RADIUS)
        .px(theme::FIELD_PADDING + 4.0)
        .items_center()
        .fill(scrim_color(theme, dim_factor));
    if centered {
        scrim = scrim.py(theme::FIELD_PADDING).justify_center();
    } else {
        // Anchored to the top so the input stays put as results come and go.
        scrim = scrim
            .pt(theme::OMNIBOX_TOP_OFFSET)
            .pb(theme::FIELD_PADDING)
            .justify_start();
    }
    scrim
        // A fading ancestor is drawn as one layer, and the panel's backdrop blur would sample
        // only that empty layer, showing the page unblurred until the fade ends.
        .transition(Transition::none())
        .child(panel)
}

fn scrim_color(theme: &Theme, dim_factor: f32) -> elaris_ui::Color {
    theme
        .overlay_scrim
        .alpha(theme.overlay_scrim.a * dim_factor.clamp(0.0, 1.0))
}

/// What leads the input: the search engine picker, or in the bookmarks scope a chip naming it,
/// which pops in where the picker was.
fn leading(state: &AppState, theme: &Theme, reduced: bool, overlays: &mut Vec<El>) -> El {
    if state.omnibox.scope == Scope::All {
        return search_engine_selector(state, theme, overlays)
            .transition(scope_transition(reduced));
    }
    let height = if state.toolbar_address_bar() {
        theme::CLOSE_BUTTON
    } else {
        theme::OMNIBOX_SEARCH_BUTTON_HEIGHT
    };
    row()
        .key("omnibox-scope-bookmarks")
        .h(height)
        .px(theme::OMNIBOX_SEARCH_BUTTON_PADDING)
        .gap(theme::OMNIBOX_SEARCH_BUTTON_GAP)
        .center_y()
        .radius(height / 2.0)
        .fill(theme.overlay_well)
        .hover(theme.hover)
        .press(theme.press)
        .role("button")
        .label("Searching bookmarks. Click to search everything.")
        .help("Search everything (Tab)")
        .focusable(true)
        .on_press_tx(|state: &mut AppState, tx| {
            state.omnibox.set_scope(Scope::All);
            tx.animated();
            tx.focus("omnibox-input", false);
        })
        .transition(scope_transition(reduced))
        .child(icon(&super::icons::STAR, theme::OMNIBOX_SEARCH_ICON).color(theme.icon))
        .child(
            text("Bookmarks")
                .font(type_::LABEL)
                .color(theme.text)
                .single_line(),
        )
}

fn scope_transition(reduced: bool) -> Transition {
    if reduced {
        Transition::none()
    } else {
        Transition::scale(theme::OMNIBOX_SCOPE_SCALE)
    }
}

fn editor(state: &AppState, suggestions: &[Suggestion], theme: &Theme) -> El {
    let style = if state.toolbar_address_bar() {
        type_::BODY
    } else {
        theme::OMNIBOX_INPUT_TEXT
    };
    let placeholder = match state.omnibox.scope {
        Scope::All => "Search or type a URL",
        Scope::Bookmarks => "Search bookmarks",
    };
    let mut field = text_input(&state.omnibox.input, style);
    if !suggestions.is_empty() && state.omnibox.armed() {
        field = field.active_descendant(format!("omnibox-result-{}", state.omnibox.selected));
    }
    field
        .key("omnibox-input")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .selection_style(SelectionStyle::new(theme.selection).ink(theme.text))
        .placeholder(placeholder, theme.text_muted)
        .label(placeholder)
        .autofocus()
        .on_edit(|state: &mut AppState| &mut state.omnibox.input)
        .on_input_change(|state: &mut AppState, tx| {
            tx.instant();
            state.omnibox.selected = 0;
            state.omnibox.selection_moved = false;
            state.omnibox_edited();
            state.request_history_search();
        })
        .on_input_key(app::omnibox_input_key)
        .on_submit(app::submit_omnibox)
}

fn results(state: &AppState, suggestions: &[Suggestion], theme: &Theme, results_limit: f32) -> El {
    let results = col()
        .key("omnibox-results")
        .w_full()
        .max_h(results_limit.max(0.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .role("listbox")
        .label("Suggestions");
    let height = if state.toolbar_address_bar() {
        theme::ROW_HEIGHT
    } else {
        theme::OMNIBOX_ROW_HEIGHT
    };
    let mut rows = Vec::new();
    let mut y = 0.0;
    let mut selected_y = None;
    let mut previous = None;
    for (index, suggestion) in suggestions.iter().enumerate() {
        if previous != Some(suggestion.section)
            && suggestions.len() > 1
            && state.omnibox.scope == Scope::All
        {
            let label = match suggestion.section {
                Section::OpenTabs => Some("Open tabs"),
                Section::Bookmarks => Some("Bookmarks"),
                Section::Recent => Some("Recent"),
                Section::QuickActions => Some("Actions"),
                Section::Navigate => None,
            };
            if let Some(label) = label {
                rows.push(
                    row()
                        .h(theme::OMNIBOX_LABEL_HEIGHT)
                        .pl(theme::ROW_PADDING)
                        .center_y()
                        .child(text(label).font(type_::LABEL).color(theme.text_muted)),
                );
                y += theme::OMNIBOX_LABEL_HEIGHT + theme::TAB_GAP;
            }
        }
        previous = Some(suggestion.section);
        if index == state.omnibox.selected && state.omnibox.armed() {
            selected_y = Some(y);
        }
        rows.push(result_row(state, suggestion, index, height, theme));
        y += height + theme::TAB_GAP;
    }
    // Each scope keeps its own list, so switching scope brings the new rows in afresh.
    let mut content = col()
        .key(match state.omnibox.scope {
            Scope::All => "omnibox-result-rows",
            Scope::Bookmarks => "omnibox-result-rows-bookmarks",
        })
        .w_full()
        .gap(theme::TAB_GAP);
    if let Some(y) = selected_y {
        content = content.child(crate::ui::components::hover_highlight::selection(
            "omnibox-result-highlight",
            y,
            height,
            state.chrome_radius(),
            theme,
            state.sidebar.hover.reduced.get(),
            MotionSource::Panels,
        ));
    }
    results.child(content.children(rows))
}

pub(in crate::ui) fn address_bar(
    state: &AppState,
    cx: &Cx<AppState>,
    theme: &Theme,
    reduced: bool,
    overlays: &mut Vec<El>,
) -> El {
    let address = state
        .browser
        .active_tab()
        .map(|tab| tab.url.as_str())
        .filter(|url| !url.is_empty() && *url != "about:blank");
    let editing =
        state.omnibox.open && state.browser.peek.is_none() && state.tab_switcher.is_none();
    let mut bar = row()
        .key("horizontal-address-bar")
        .no_window_drag()
        .w(0.0)
        .min_w(0.0)
        .grow(1.0)
        .h(theme::HORIZONTAL_FIELD_HEIGHT)
        .px(theme::ROW_PADDING)
        .gap(theme::ROW_GAP)
        .center_y()
        .radius(theme::HORIZONTAL_FIELD_RADIUS)
        .continuous_corners()
        .fill(theme.address_field)
        .token_motion(if reduced {
            elaris_ui::Spring::NONE
        } else {
            theme::OMNIBOX_MOTION
        });
    if !editing && state.browser.active_tab().is_some() {
        bar = bar.child(super::sidebar::site_controls(theme, theme::CLOSE_BUTTON).press_scale(1.0));
    }
    if editing {
        let suggestions = state.suggestions();
        let mut engine_menu = Vec::new();
        bar = bar
            .child(leading(state, theme, reduced, &mut engine_menu))
            .child(editor(state, &suggestions, theme));
        if let Some([x, y, width, height]) = cx.window_layout("horizontal-address-bar") {
            let top = y + height + theme::NAV_GAP;
            overlays.push(
                el().key("address-results-dismiss")
                    .absolute(0.0, super::bookmarks::top_chrome_height(state))
                    .w_full()
                    .h_full()
                    .a11y_hidden()
                    .on_press_tx(|state: &mut AppState, tx| {
                        state.omnibox.close();
                        tx.focus(super::viewport::focus_key(&state.browser), false);
                    }),
            );
            if !suggestions.is_empty() || state.address_error.is_some() {
                let available = cx
                    .layout_size("window")
                    .map_or(theme::OMNIBOX_MAX_HEIGHT, |size| size[1] - top)
                    .min(theme::OMNIBOX_MAX_HEIGHT);
                let panel = col()
                    .key("address-suggestions")
                    .absolute(x, top)
                    .w(width)
                    .padding(theme::OMNIBOX_PADDING)
                    .radius(theme::ADDRESS_SUGGESTIONS_RADIUS)
                    .continuous_corners()
                    .fill(theme.overlay_panel)
                    // Not mirrored over the window yet: Rune's blur frosts the interface under
                    // the glass, which shows the page through it.
                    .backdrop_blur(theme::OMNIBOX_BACKDROP_BLUR)
                    .liquid_glass(
                        glass(state),
                        theme.overlay_glass,
                        theme::OMNIBOX_BACKDROP_BLUR,
                    )
                    .border(theme::OMNIBOX_BORDER_WIDTH, theme.overlay_border)
                    .shadow(
                        theme::OMNIBOX_SHADOW_Y,
                        theme::OMNIBOX_SHADOW_BLUR,
                        theme.overlay_shadow,
                    )
                    .preserve_focus_on_press(true)
                    .transition(if reduced {
                        Transition::none()
                    } else {
                        Transition::offset(0.0, -theme::TAB_GAP).combined(Transition::opacity())
                    })
                    .child(results(
                        state,
                        &suggestions,
                        theme,
                        available - 2.0 * theme::OMNIBOX_PADDING,
                    ));
                overlays.push(if let Some(error) = &state.address_error {
                    panel.child(
                        text(error)
                            .font(type_::LABEL)
                            .color(theme.text_muted)
                            .px(theme::ROW_PADDING),
                    )
                } else {
                    panel
                });
            }
        }
        // The picker must receive presses before the suggestions and their dismissal surface.
        overlays.extend(engine_menu);
    } else {
        let label = address
            .map(elaris_core::address::compact_address)
            .unwrap_or("Search or type a URL");
        let translate = super::translate::button(state, theme, overlays);
        let star = super::bookmarks::star(state, theme, overlays);
        // Standing in for the sidebar's launcher, the vertical layout's bar keeps its copy button.
        let copy_link = address
            .filter(|_| !state.horizontal_tabs())
            .map(|url| super::sidebar::copy_link(state, url, theme, reduced));
        let zoom = super::sidebar::header::zoom_indicator(state, theme, overlays);
        let activity = state
            .browser
            .active_tab()
            .map(|tab| super::permission_prompt::address_indicators(tab, theme))
            .unwrap_or_default();
        bar = bar.child(
            row()
                .key("omnibox-launcher")
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .h_full()
                .center_y()
                .role("button")
                .label("Search or type a URL")
                .help(state.status().or(address).unwrap_or("Search or type a URL"))
                .focusable(true)
                .shortcut_hint("cmd+l")
                .on_press_tx(app::open_from_launcher)
                .child(
                    text(label)
                        .font(type_::BODY)
                        .color(if address.is_some() {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .single_line()
                        .truncate()
                        .grow(1.0),
                )
                .children(activity)
                .children(translate)
                .children(star)
                .children(copy_link)
                .children(zoom),
        );
    }
    if !editing {
        bar = bar.children(state.browser.active_tab().and_then(|tab| {
            super::loading_bar::loading_bar(
                "address",
                tab,
                theme::HORIZONTAL_FIELD_RADIUS,
                theme,
                reduced,
            )
        }));
    }
    bar
}

fn search_engine_selector(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) -> El {
    let settings = &state.settings;
    let engine = settings.search_engine;
    let label = format!("Search engine: {}", settings.search_engine_label(engine));
    let height = if state.toolbar_address_bar() {
        theme::CLOSE_BUTTON
    } else {
        theme::OMNIBOX_SEARCH_BUTTON_HEIGHT
    };
    let trigger = row()
        .key("search-engine-button")
        .h(height)
        .px(theme::OMNIBOX_SEARCH_BUTTON_PADDING)
        .gap(theme::OMNIBOX_SEARCH_BUTTON_GAP)
        .center_y()
        .radius(height / 2.0)
        .fill(theme.overlay_well)
        .hover(theme.hover)
        .press(theme.press)
        .press_scale(if state.toolbar_address_bar() {
            1.0
        } else {
            theme::PRESS_SCALE
        })
        .label(label.clone())
        .help(format!("{label}. Click to change."))
        .role("button")
        .focusable(true)
        .on_press(|state: &mut AppState| {
            state.omnibox.search_engine_menu_open = !state.omnibox.search_engine_menu_open;
        })
        .child(super::icons::search_engine(
            engine,
            theme::OMNIBOX_SEARCH_ICON,
            theme.icon,
        ))
        .child(icon(&super::icons::CHEVRON_DOWN, theme::OMNIBOX_SEARCH_CHEVRON).color(theme.icon));
    let mut menu = Menu::new("search-engine-menu")
        .trigger(trigger)
        .group_label("Search with");
    for option in SearchEngine::all(&settings.custom_search_engines) {
        menu = menu.item(
            MenuItem::new(settings.search_engine_label(option))
                .lead(super::icons::search_engine(option, theme::ICON, theme.icon))
                .checked(option == engine)
                .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                    state.set_search_engine(option);
                    state.omnibox.search_engine_menu_open = false;
                    tx.focus("omnibox-input", false);
                }),
        );
    }
    let menu = menu
        .open(state.omnibox.search_engine_menu_open)
        .on_close(|state: &mut AppState| state.omnibox.search_engine_menu_open = false);
    menu.build(state, theme, overlays)
}

fn result_row(
    state: &AppState,
    suggestion: &Suggestion,
    index: usize,
    height: f32,
    theme: &Theme,
) -> El {
    let glyph = glyph_for(state, suggestion, theme);
    let choice = suggestion.clone();
    let key = format!("omnibox-result-{index}");
    let reduced = state.sidebar.hover.reduced.get();
    let delay = (index as f32 * theme::OMNIBOX_ROW_STAGGER).min(theme::OMNIBOX_ROW_STAGGER_MAX);
    let recent_url = match &suggestion.action {
        Action::VisitRecent(url) if suggestion.section == Section::Recent => Some(url.clone()),
        _ => None,
    };
    let mut result = row()
        .key(key)
        .enter_delay(if reduced { 0.0 } else { delay })
        .transition(if reduced {
            Transition::none()
        } else {
            Transition::offset(0.0, theme::OMNIBOX_ROW_ENTER_OFFSET).combined(Transition::opacity())
        })
        .w_full()
        .h(height)
        .px(theme::ROW_PADDING)
        .gap(theme::ROW_GAP)
        .center_y()
        .radius(state.chrome_radius())
        .continuous_corners()
        .label(if suggestion.detail.is_empty() {
            suggestion.title.clone()
        } else {
            format!("{}, {}", suggestion.title, suggestion.detail)
        })
        .role("option")
        .hover_group()
        .on_hover_change(move |state: &mut AppState, inside, tx| {
            if inside && (state.omnibox.selected != index || !state.omnibox.armed()) {
                state.omnibox.selected = index;
                state.omnibox.selection_moved = true;
                tx.animated();
            } else {
                tx.live_only();
            }
        })
        .on_press_tx(move |state: &mut AppState, tx| {
            state.choose_suggestion(choice.clone(), tx);
        });
    result = result.child(el().size(theme::ICON, theme::ICON).center().child(glyph));
    let mut content = row().grow(1.0).min_w(0.0).gap(theme::ROW_GAP).center_y();
    content = content.child(
        text(&suggestion.title)
            .font(type_::BODY)
            .color(theme.text)
            .single_line()
            .truncate()
            .shrink(),
    );
    if !suggestion.detail.is_empty() {
        content = content.child(
            text("—")
                .font(type_::LABEL)
                .color(theme.text_muted)
                .single_line(),
        );
        let detail = text(&suggestion.detail)
            .font(type_::LABEL)
            .color(theme.text_muted)
            .single_line()
            .truncate()
            .grow(1.0)
            .min_w(0.0);
        content = content.child(detail);
    }
    if let Some(url) = recent_url {
        let label = format!("Remove {} from recent searches", suggestion.title);
        let remove = controls::icon_button(
            &format!("omnibox-remove:{index}"),
            &label,
            &super::icons::CLOSE,
            theme::ICON_BUTTON,
            theme,
        )
        .group_opacity(
            if state.omnibox.selected == index {
                1.0
            } else {
                0.0
            },
            1.0,
        )
        .focusable(true)
        .on_press(move |state: &mut AppState| state.remove_history_address(url.clone()));
        if suggestion.detail.is_empty() {
            content = content.child(el().grow(1.0).min_w(0.0));
        }
        content = content.child(remove);
    }
    result.child(content)
}

fn glyph_for(state: &AppState, suggestion: &Suggestion, theme: &Theme) -> El {
    if let Action::SwitchTab(id) = suggestion.action
        && let Some(favicon) = state.browser.tab(id).and_then(|tab| tab.favicon.as_ref())
    {
        return el().size(theme::ICON, theme::ICON).center().pixels(favicon);
    }

    let glyph = match suggestion.glyph {
        Glyph::Search => &super::icons::SEARCH,
        Glyph::Page => &super::icons::PAGE,
        Glyph::History => &super::icons::HISTORY,
        Glyph::Bookmark => &super::icons::STAR,
        Glyph::NewTab => &super::icons::PLUS,
        Glyph::Reload => &super::icons::RELOAD,
        Glyph::Close => &super::icons::CLOSE,
        Glyph::Sidebar => &super::icons::SIDEBAR,
        Glyph::Settings => &super::icons::SITE_CONTROLS,
    };
    icon(glyph, theme::ICON).color(theme.icon)
}

/// Whether the omnibox panels draw glass. On macOS that's Liquid Glass when glass is on. Elsewhere
/// they frost, but Rune's blur can't sample a web page's native surface, so over one they stay
/// opaque.
fn glass(state: &AppState) -> bool {
    if cfg!(elaris_ui = "macos") {
        theme::glass(&state.settings)
    } else {
        !state
            .browser
            .visible_tabs()
            .into_iter()
            .flatten()
            .filter_map(|id| state.browser.tab(id))
            .any(|tab| !tab.is_internal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use elaris_ui::{Env, Runtime};
    use std::sync::OnceLock;

    static RECENT_SUGGESTION: OnceLock<Suggestion> = OnceLock::new();

    #[test]
    fn native_glass_scrim_keeps_a_small_dismissal_cue_without_full_dimming() {
        let theme = theme::for_settings(&elaris_core::settings::Settings::default(), false);
        let none = scrim_color(&theme, 0.0);
        let reduced = scrim_color(&theme, theme::NATIVE_GLASS_SCRIM_FACTOR);
        let existing = scrim_color(&theme, 1.0);
        assert_eq!(none.a, 0.0);
        assert_eq!(
            reduced.a,
            theme.overlay_scrim.a * theme::NATIVE_GLASS_SCRIM_FACTOR
        );
        assert_eq!(existing, theme.overlay_scrim);
    }

    fn recent_row(state: &AppState, _cx: &mut Cx<AppState>) -> El {
        let theme = theme::for_settings(&state.settings, true);
        result_row(
            state,
            RECENT_SUGGESTION.get().expect("recent suggestion is set"),
            0,
            theme::OMNIBOX_ROW_HEIGHT,
            &theme,
        )
    }

    #[test]
    fn recent_search_removal_sits_at_the_row_trailing_inset() {
        RECENT_SUGGESTION
            .set(Suggestion {
                section: Section::Recent,
                title: "Elaris Browser".to_owned(),
                detail: "www.elarisbrowser.com".to_owned(),
                glyph: Glyph::History,
                action: Action::VisitRecent("https://www.elarisbrowser.com/".to_owned()),
            })
            .unwrap();
        let state = AppState::new(None);
        let mut runtime = Runtime::new(state, recent_row, (960.0, 640.0), Env::new(false, 1.0));
        runtime.frame(0.0);

        let rect = |key: &str| {
            runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let row = rect("omnibox-result-0");
        let remove = rect("omnibox-remove:0");
        let trailing_inset = row[0] + row[2] - remove[0] - remove[2];
        assert_eq!(trailing_inset, theme::ROW_PADDING);
    }
}
