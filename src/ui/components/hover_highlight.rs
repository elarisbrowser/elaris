// SPDX-License-Identifier: GPL-3.0-only

//! Shared hover highlights for tabs and sidebar items.

use elaris_ui::{Color, Cx, El, MotionSource, Spring, Tx, el};

use crate::app::AppState;
use crate::ui::theme::{self, Theme};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Group {
    Controls,
    Tabs,
    Favourites,
    HorizontalTabs,
}

pub(crate) struct Target {
    key: String,
    group: Group,
}

/// Controls paint hover and press feedback on their own rounded surface. Other groups share a
/// moving highlight, so they drop their own press overlay.
pub(crate) fn attach(element: El, key: &str, group: Group) -> El {
    attach_with(element, key, group, |_, _, _| {})
}

/// [`attach`], also running `also` on each hover change, for a control with its own hover state.
pub(crate) fn attach_with(
    element: El,
    key: &str,
    group: Group,
    also: impl Fn(&mut AppState, bool, &mut Tx) + 'static,
) -> El {
    let key = key.to_owned();
    let element = if group == Group::Controls {
        element
    } else {
        element.press(Color::TRANSPARENT)
    };
    element
        .on_hover_change(move |state: &mut AppState, inside, tx| {
            if group != Group::Controls {
                update(state, &key, group, inside, tx);
            }
            also(state, inside, tx);
        })
        .diagnostic_animation_source(MotionSource::Hover)
}

/// Whether the pointer is over the element keyed `key`.
pub(crate) fn hovered(state: &AppState, key: &str) -> bool {
    state
        .hover_highlight
        .as_ref()
        .is_some_and(|target| target.key == key)
}

pub(crate) fn update(
    state: &mut AppState,
    key: &str,
    group: Group,
    inside: bool,
    tx: &mut Tx,
) -> bool {
    if inside {
        state.hover_highlight = Some(Target {
            key: key.to_owned(),
            group,
        });
    } else if state
        .hover_highlight
        .as_ref()
        .is_some_and(|target| target.key == key)
    {
        state.hover_highlight = None;
    } else {
        return false;
    }
    tx.animated();
    true
}

pub(crate) fn view(
    state: &AppState,
    cx: &Cx<AppState>,
    theme: &Theme,
    reduced: bool,
) -> Option<El> {
    let target = state.hover_highlight.as_ref()?;
    if state.tab_drag.has_preview()
        || !state.browser.window_focused()
        || state.tab_switcher.is_some()
        || state.context_menu().is_some()
        || state.page_menu.open()
    {
        return None;
    }
    let [mut x, mut y, mut width, mut height] = cx.window_layout(&target.key)?;
    let (key, clip, radius): (String, Option<&str>, f32) = match target.group {
        Group::Controls => return None,
        Group::Tabs => (
            "tabs-hover".into(),
            Some("tabs-scroll"),
            state.chrome_radius(),
        ),
        Group::Favourites => (
            "favourite-hover".into(),
            Some("sidebar"),
            theme::FAVOURITE_TILE_RADIUS,
        ),
        Group::HorizontalTabs => (
            "horizontal-tabs-hover".into(),
            Some(crate::ui::horizontal_tabs::SCROLL),
            theme::ROW_RADIUS,
        ),
    };
    if let Some(clip) = clip {
        let [left, top, w, h] = cx.window_layout(clip)?;
        let right = (x + width).min(left + w);
        let bottom = (y + height).min(top + h);
        x = x.max(left);
        y = y.max(top);
        width = right - x;
        height = bottom - y;
    }
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let motion = if reduced {
        Spring::NONE
    } else {
        theme::HIGHLIGHT_MOTION
    };
    Some(
        el().key(key)
            .absolute(0.0, 0.0)
            .size(width, height)
            .offset(x, y)
            .offset_motion(motion)
            .motion(motion)
            .press_scale_of(&target.key)
            .radius(radius)
            .continuous_corners()
            .fill(theme.hover)
            .inert()
            .a11y_hidden()
            .diagnostic_animation_source(MotionSource::Hover),
    )
}

pub(crate) fn selection(
    key: &str,
    y: f32,
    height: f32,
    radius: f32,
    theme: &Theme,
    reduced: bool,
    source: MotionSource,
) -> El {
    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(height)
        .offset(0.0, y)
        .offset_motion(if reduced {
            Spring::NONE
        } else {
            theme::HIGHLIGHT_MOTION
        })
        .radius(radius)
        .fill(theme.overlay_selected)
        .inert()
        .a11y_hidden()
        .diagnostic_animation_source(source)
}
