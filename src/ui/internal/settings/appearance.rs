// SPDX-License-Identifier: GPL-3.0-only

//! Appearance: dark mode, accent and font, the window's glass and grain, and motion.

use elaris_ui::tok::space;
use elaris_ui::tok::type_;
use elaris_ui::{Drag, El, Key, Phase, col, el, row, text, text_input};
use elaris_ui_kit::SegmentedControl;
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
use crate::platform::haptics::{self, Haptic};
use crate::ui::components::menu::Dropdown;
use crate::ui::components::widgets::{row_title, setting, setting_icon, switch_kit};
use crate::ui::customize::{self, Change};
use crate::ui::icons;
use crate::ui::internal::PageContext;
use crate::ui::theme::{self, Theme};
use elaris_core::appearance::{AccentColor, GlassStyle};

use super::section;

const ACCENT_SWATCH_SIZE: f32 = 36.0;
const ACCENT_DOT_SIZE: f32 = 20.0;
const ACCENT_GAP: f32 = 5.0;
const SLIDER_HEIGHT: f32 = 22.0;
const SLIDER_TRACK: f32 = 4.0;
const SLIDER_KNOB: f32 = 16.0;
const SLIDER_TRAVEL: f32 = theme::PAGE_CONTROL_WIDTH - SLIDER_KNOB;

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    let mut sections = vec![colours(cx), background(cx), fonts(cx)];
    // The glass material is macOS only, so Linux offers no glass settings.
    if !cfg!(elaris_ui = "linux") {
        sections.push(glass(cx));
    }
    sections.extend([grain(cx), motion(cx)]);
    sections
}

fn colours(cx: &mut PageContext) -> El {
    let state = cx.state;
    let force_dark = elaris_ui_kit::Switch::new(state.settings.force_dark)
        .standard()
        .label("Force dark mode")
        .hide_label()
        .on_toggle(|state: &mut AppState| state.set_force_dark(!state.settings.force_dark))
        .build(&switch_kit(&cx.kit));
    section(
        "Colour",
        cx.theme,
        [
            setting(
                cx,
                "Force dark mode",
                "Darken web pages that don’t provide a dark theme of their own.",
                force_dark,
            ),
            setting(
                cx,
                "Accent colour",
                "Choose the colour used for interactive emphasis.",
                accent_color_control(state.settings.accent_color, cx.theme),
            ),
        ],
    )
}

fn glass(cx: &mut PageContext) -> El {
    let state = cx.state;
    let glass = elaris_ui_kit::Switch::new(state.settings.glass_enabled)
        .standard()
        .label("Glass")
        .hide_label()
        .on_toggle_tx(|state: &mut AppState, tx| {
            state.set_glass_enabled(!state.settings.glass_enabled);
            tx.animated();
        })
        .build(&switch_kit(&cx.kit));
    let mut rows = vec![setting_icon(
        cx,
        &icons::GLASS,
        "Glass",
        "What is behind the window shows through the tabs and the frame, blurred",
        glass,
    )];
    // The other glass settings only show through glass, so their rows leave while glass is off.
    if state.settings.glass_enabled {
        let style = SegmentedControl::new(
            &GlassStyle::ALL.map(GlassStyle::label),
            GlassStyle::ALL
                .iter()
                .position(|style| *style == state.settings.glass_style),
        )
        .width(Some(theme::PAGE_CONTROL_WIDTH))
        .label("Glass style")
        .on_pick(|state: &mut AppState, index, _| state.set_glass_style(GlassStyle::ALL[index]))
        .build(&cx.kit);
        rows.push(setting_icon(
            cx,
            &icons::DROP,
            "Glass style",
            "Frosted, or the Mac's Liquid Glass",
            style,
        ));
        rows.push(setting_icon(
            cx,
            &icons::CONTRAST,
            "Transparency",
            "From the space's colour on the glass to clear glass",
            percent_slider(
                state,
                cx.theme,
                "transparency-slider",
                "Transparency",
                |state| 100u8.saturating_sub(state.settings.tint_opacity),
                |state, value| state.set_tint_opacity(100u8.saturating_sub(value)),
            ),
        ));
    }
    section("Glass", cx.theme, rows)
}

const FONT_SEARCH: &str = "settings-font-search";

/// The window's own colour over the glass, picked the same way as in the Customize popover:
/// the copy and a reset on top, then the colour area beside its sliders.
fn background(cx: &mut PageContext) -> El {
    let settings = &cx.state.settings;
    let apply = |state: &mut AppState, change, _: &mut _| state.apply_customize(change);
    let area = customize::color_square(settings, theme::PAGE_COLOR_AREA_HEIGHT, apply);
    let sliders = customize::color_sliders(settings, cx.theme, apply);
    let color_code = customize::color_code_input(
        &cx.state.customize_color_input,
        cx.theme,
        "settings-background-color-input",
        |state: &mut AppState| &mut state.customize_color_input,
        |state: &mut AppState, tx| {
            if let Some(color) = customize::parse_color_code(&state.customize_color_input.text) {
                tx.animated();
                state.apply_customize(Change::Color(Some(color)));
            }
        },
    );
    // Always present, so the row doesn't change shape as the colour is set.
    let reset = Button::new("Reset")
        .variant(ButtonVariant::GhostMuted)
        .disabled(settings.background_color.is_none())
        .on_press(|state: &mut AppState| state.apply_customize(Change::Color(None)))
        .build(&cx.kit)
        .key("background-reset");
    let copy = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(theme::PAGE_ROW_COPY_GAP)
        .child(row_title("Window colour", cx.theme))
        .child(
            text("Tint the window behind the interface. Opacity sets how strongly it shows.")
                .font(type_::BODY)
                .color(cx.theme.text_muted)
                .wrap(),
        );
    let header = row()
        .w_full()
        .gap(theme::PAGE_ROW_GAP)
        .center_y()
        .child(copy)
        .child(reset);
    let picker = if cx.compact {
        col().w_full().gap(space::S3).child(area).child(sliders)
    } else {
        // Two equal halves: the colour area, and the sliders centred beside it.
        row()
            .w_full()
            .gap(theme::PAGE_ROW_GAP)
            .child(col().w(0.0).grow(1.0).child(area))
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .h(theme::PAGE_COLOR_AREA_HEIGHT)
                    .justify_center()
                    .child(sliders),
            )
    };
    let body = col()
        .w_full()
        .gap(theme::PAGE_ROW_PADDING)
        .child(header)
        .child(picker)
        .child(color_code);
    section("Background", cx.theme, [body])
}

fn fonts(cx: &mut PageContext) -> El {
    let state = cx.state;
    let input = text_input(&state.font_search, type_::BODY)
        .key(FONT_SEARCH)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(cx.theme.text)
        .caret(cx.theme.text, cx.theme.selection)
        .no_focus_ring()
        .placeholder("Search fonts", cx.theme.text_muted)
        .label("Search fonts")
        .on_edit(|state: &mut AppState| &mut state.font_search)
        .on_input_key(|state: &mut AppState, event, _| {
            if event.key == Key::Escape {
                state.font_picker_open = false;
                true
            } else {
                false
            }
        });
    let search = row()
        .h(theme::FIELD_HEIGHT)
        .min_h(theme::FIELD_HEIGHT)
        .center_y()
        .px(theme::FIELD_PADDING)
        .radius(theme::FIELD_RADIUS)
        .continuous_corners()
        .fill(cx.theme.overlay_control)
        .child(input);
    let families = if state.font_picker_open {
        state.font_choices()
    } else {
        vec![state.settings.font.clone()]
    };
    let font = Dropdown::new("settings-font", "Interface font")
        .options(families.into_iter().map(|family| (family.clone(), family)))
        .current(state.settings.font.clone())
        .open(state.font_picker_open)
        .search(search)
        .on_toggle(|state, tx| {
            state.toggle_font_picker();
            if state.font_picker_open {
                tx.focus_when_shown(FONT_SEARCH, false);
            }
        })
        .on_close(|state| state.font_picker_open = false)
        .on_choose(|state, family: String| {
            state.set_font(&family);
            state.font_picker_open = false;
        })
        .build(state, cx.theme, cx.overlays);
    section(
        "Fonts",
        cx.theme,
        [setting(
            cx,
            "Interface font",
            "Used for tabs, menus, and settings.",
            font,
        )],
    )
}

fn grain(cx: &mut PageContext) -> El {
    let state = cx.state;
    let grain = elaris_ui_kit::Switch::new(state.settings.grain_enabled)
        .standard()
        .label("Grain")
        .hide_label()
        .on_toggle_tx(|state: &mut AppState, tx| {
            state.set_grain_enabled(!state.settings.grain_enabled);
            tx.animated();
        })
        .build(&switch_kit(&cx.kit));
    let mut rows = vec![setting_icon(
        cx,
        &icons::GRAIN,
        "Grain",
        "A still noise over the window",
        grain,
    )];
    // The intensity only shows while grain is on, like the other glass settings.
    if state.settings.grain_enabled {
        rows.push(setting_icon(
            cx,
            &icons::CONTRAST,
            "Intensity",
            "How strong the noise is",
            percent_slider(
                state,
                cx.theme,
                "grain-slider",
                "Intensity",
                |state| state.settings.grain,
                |state, value| state.set_grain(value),
            ),
        ));
    }
    section("Grain", cx.theme, rows)
}

fn motion(cx: &mut PageContext) -> El {
    let reduce_motion = elaris_ui_kit::Switch::new(cx.state.settings.reduce_motion)
        .standard()
        .label("Reduce motion")
        .hide_label()
        .on_toggle(|state: &mut AppState| state.set_reduce_motion(!state.settings.reduce_motion))
        .build(&switch_kit(&cx.kit));
    let reduce_motion = setting(
        cx,
        "Reduce motion",
        "Minimise animations and transitions throughout Elaris.",
        reduce_motion,
    );
    section("Motion", cx.theme, [reduce_motion])
}

fn accent_color_control(selected: AccentColor, theme: &Theme) -> El {
    let mut choices = row()
        .key("accent-colour-options")
        .role("radiogroup")
        .label("Accent colour")
        .w(ACCENT_SWATCH_SIZE * AccentColor::ALL.len() as f32
            + ACCENT_GAP * (AccentColor::ALL.len() - 1) as f32)
        .gap(ACCENT_GAP)
        .center_y();

    for (index, accent) in AccentColor::ALL.into_iter().enumerate() {
        let is_selected = selected == accent;
        let mut choice = el()
            .key(format!("accent-colour-{}", accent.config_key()))
            .role("radio")
            .label(accent.label())
            .checked(is_selected)
            .position_in_set(index + 1, AccentColor::ALL.len())
            .size(ACCENT_SWATCH_SIZE, ACCENT_SWATCH_SIZE)
            .radius(ACCENT_SWATCH_SIZE / 2.0)
            .center()
            .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
            .hover(theme.hover)
            .press(theme.press)
            .on_press(move |state: &mut AppState| state.set_accent_color(accent))
            .child(
                el().key("swatch")
                    .size(ACCENT_DOT_SIZE, ACCENT_DOT_SIZE)
                    .radius(ACCENT_DOT_SIZE / 2.0)
                    .fill(theme::accent_color(accent))
                    .a11y_hidden(),
            );
        if is_selected {
            choice = choice.border(3.0, theme.accent);
        }
        choices = choices.child(choice);
    }

    choices
}

/// Writes a slider value, snapping once as it reaches either end.
fn set_with_haptic(
    state: &mut AppState,
    value: u8,
    get: fn(&AppState) -> u8,
    set: fn(&mut AppState, u8),
) {
    let before = get(state);
    set(state, value);
    if before != value && matches!(value, 0 | 100) {
        haptics::play(Haptic::Snap);
    }
}

/// A 0 through 100 slider for the value `get` reads from the state and `set` writes back.
fn percent_slider(
    state: &AppState,
    theme: &Theme,
    key: &'static str,
    label: &'static str,
    get: fn(&AppState) -> u8,
    set: fn(&mut AppState, u8),
) -> El {
    let value = get(state).min(100);
    let position = SLIDER_KNOB / 2.0 + f32::from(value) / 100.0 * SLIDER_TRAVEL;
    el().key(key)
        .role("slider")
        .label(label)
        .range_value(f64::from(value), 0.0, 100.0)
        .range_step(1.0)
        .a11y_value(format!("{value}%"))
        .size(theme::PAGE_CONTROL_WIDTH, SLIDER_HEIGHT)
        .on_step(move |state: &mut AppState, steps, _| {
            let next = (i16::from(get(state)) + steps as i16).clamp(0, 100) as u8;
            set_with_haptic(state, next, get, set);
        })
        .on_drag(
            move |state: &mut AppState, drag: &mut Drag, _| match drag.phase {
                Phase::Down => {
                    drag.data = f32::from(get(state));
                    set(state, slider_value_at(drag.x));
                }
                Phase::Move => set_with_haptic(state, slider_value_at(drag.x), get, set),
                Phase::Up if drag.cancelled() => set(state, drag.data.clamp(0.0, 100.0) as u8),
                Phase::Up => {}
            },
        )
        .child(
            el().key("track")
                .absolute(0.0, (SLIDER_HEIGHT - SLIDER_TRACK) / 2.0)
                .size(theme::PAGE_CONTROL_WIDTH, SLIDER_TRACK)
                .radius(SLIDER_TRACK / 2.0)
                .fill(theme.control_border),
        )
        .child(
            el().key("fill")
                .absolute(0.0, (SLIDER_HEIGHT - SLIDER_TRACK) / 2.0)
                .size(position, SLIDER_TRACK)
                .radius(SLIDER_TRACK / 2.0)
                .fill(theme.focus),
        )
        .child(
            el().key("knob")
                .absolute(
                    position - SLIDER_KNOB / 2.0,
                    (SLIDER_HEIGHT - SLIDER_KNOB) / 2.0,
                )
                .size(SLIDER_KNOB, SLIDER_KNOB)
                .radius(SLIDER_KNOB / 2.0)
                .fill(theme.icon),
        )
}

/// The 0 through 100 value under a pointer `x` points from the slider's left edge.
fn slider_value_at(x: f32) -> u8 {
    (((x - SLIDER_KNOB / 2.0) / SLIDER_TRAVEL).clamp(0.0, 1.0) * 100.0).round() as u8
}
