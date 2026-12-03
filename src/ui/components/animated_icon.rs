// SPDX-License-Identifier: GPL-3.0-only

//! Icons that play a short animation while hovered. An `AnimatedIcon` pairs a static rest glyph
//! with a motion glyph whose SMIL `<animate>` elements Rune plays on mount. While the pointer is
//! over the control, the motion glyph replaces the rest glyph under its own key, so each hover
//! mounts it afresh and it plays from the start. Off the hover, the rest glyph returns in the
//! same pose the motion glyph starts and ends in.
//!
//! Motion glyphs are hand-written SMIL, ported from the motion of lucide-animated (MIT). Add a
//! motion glyph with a `static` `Icon` whose body animates only `currentColor` shapes.

use elaris_ui::{Color, Drag, El, Icon, MotionSource, Phase, Spring, Transition, Tx, el, icon};
use std::time::Duration;

use crate::app::AppState;

/// A glyph that plays `motion` while its owner is hovered and shows `rest` otherwise. The owner
/// is the element that carries the hover handler, so the same icon can appear twice on screen
/// (a toolbar button and a menu row) and each plays only for its own hover.
pub(crate) struct AnimatedIcon {
    rest: &'static Icon,
    motion: &'static Icon,
    pressed: Option<&'static Icon>,
    duration: Duration,
}

impl AnimatedIcon {
    /// `duration` mirrors the motion glyph's SMIL duration so hover exits can let it finish.
    pub(crate) const fn new(
        rest: &'static Icon,
        motion: &'static Icon,
        duration: Duration,
    ) -> Self {
        Self {
            rest,
            motion,
            pressed: None,
            duration,
        }
    }

    const fn with_pressed(
        rest: &'static Icon,
        motion: &'static Icon,
        pressed: &'static Icon,
        duration: Duration,
    ) -> Self {
        Self {
            rest,
            motion,
            pressed: Some(pressed),
            duration,
        }
    }
}

/// A mounted motion glyph and the time at which its SMIL animation finishes.
pub(crate) struct Run {
    generation: u64,
    until: f64,
}

/// Adds a short runway after hover ends, accounting for the next UI frame mounting SMIL.
const RUNWAY: Duration = Duration::from_millis(20);

/// Records `owner` as hovered on each pointer change. Leaving clears only the owner that was
/// hovered, while its motion glyph remains mounted until its SMIL run finishes.
pub(crate) fn hover_change(
    owner: impl Into<String>,
    animated: &'static AnimatedIcon,
) -> impl Fn(&mut AppState, bool, &mut Tx) + 'static {
    let owner = owner.into();
    move |state, inside, tx| {
        if set_hovered(&mut state.animated_icon_hover, &owner, inside) {
            if inside {
                if !reduced_motion(state) {
                    start(state, &owner, animated, tx.clock());
                    tx.wake_after(animated.duration + RUNWAY);
                }
            } else {
                finish_after_run(state, &owner, tx);
            }
            tx.animated();
        }
    }
}

/// Tracks the held pointer state for an icon control. The motion is a reversible held pose,
/// rather than a one-shot animation that restarts on every click.
pub(crate) fn press_change(
    owner: impl Into<String>,
) -> impl Fn(&mut AppState, &mut Drag, &mut Tx) + 'static {
    let owner = owner.into();
    move |state, drag, tx| {
        let pressed = match drag.phase {
            Phase::Down => true,
            Phase::Move => return,
            Phase::Up => false,
        };
        if pressed {
            state.animated_icon_pressed = Some(owner.clone());
        } else if state.animated_icon_pressed.as_deref() == Some(&owner) {
            state.animated_icon_pressed = None;
        } else {
            return;
        }
        tx.animated();
    }
}

/// Removes finished runs after the application poll, unless a hover or menu highlight still owns
/// the glyph. Returns whether rendering needs another commit.
pub(crate) fn settle(state: &mut AppState, clock: f64, tx: &mut Tx) -> bool {
    let hovered = state.animated_icon_hover.as_deref();
    let highlighted = state.context_menu_highlight.as_deref();
    let before = state.animated_icon_runs.len();
    state
        .animated_icon_runs
        .retain(|owner, run| keep_run(owner, run, clock, hovered, highlighted));
    let changed = before != state.animated_icon_runs.len();
    if changed {
        tx.animated();
    }
    changed
}

fn start(state: &mut AppState, owner: &str, animated: &'static AnimatedIcon, clock: f64) {
    state.animated_icon_sequence = state.animated_icon_sequence.wrapping_add(1);
    let generation = state.animated_icon_sequence;
    state.animated_icon_runs.insert(
        owner.to_owned(),
        Run {
            generation,
            until: clock + animated.duration.as_secs_f64() + RUNWAY.as_secs_f64(),
        },
    );
}

fn reduced_motion(state: &AppState) -> bool {
    state.settings.reduce_motion || state.sidebar.hover.reduced.get()
}

fn keep_run(
    owner: &str,
    run: &Run,
    clock: f64,
    hovered: Option<&str>,
    highlighted: Option<&str>,
) -> bool {
    clock < run.until || hovered == Some(owner) || highlighted == Some(owner)
}

fn finish_after_run(state: &mut AppState, owner: &str, tx: &mut Tx) {
    let Some(run) = state.animated_icon_runs.get(owner) else {
        return;
    };
    let remaining = run.until - tx.clock();
    if remaining > 0.0 {
        tx.wake_after(Duration::from_secs_f64(remaining));
    } else {
        state.animated_icon_runs.remove(owner);
    }
}

/// Updates `slot` for a pointer change on `owner`, returning whether it changed.
fn set_hovered(slot: &mut Option<String>, owner: &str, inside: bool) -> bool {
    let hovered = slot.as_deref() == Some(owner);
    if inside {
        if hovered {
            return false;
        }
        *slot = Some(owner.to_owned());
        true
    } else if hovered {
        *slot = None;
        true
    } else {
        false
    }
}

/// `icon` at `size`: its motion glyph while `owner` is hovered (and not `reduced`), its rest glyph
/// otherwise. `key` names the element and is suffixed per variant, so the two keep separate
/// nodes and the motion glyph replays on each hover.
pub(crate) fn glyph(
    state: &AppState,
    animated: &'static AnimatedIcon,
    owner: &str,
    key: &str,
    size: f32,
    color: Color,
    reduced: bool,
) -> El {
    // A menu row also plays while it is the keyboard-focused row, which is how a menu opened under
    // a still pointer shows its first row before the pointer moves.
    let run = state.animated_icon_runs.get(owner);
    let hovered = !reduced
        && (state.animated_icon_hover.as_deref() == Some(owner)
            || state.context_menu_highlight.as_deref() == Some(owner)
            || run.is_some());
    let pressed = !reduced && state.animated_icon_pressed.as_deref() == Some(owner);
    if let Some(arrow) = animated.pressed {
        return download_glyph(key, size, color, reduced, pressed, arrow)
            .diagnostic_animation_source(MotionSource::AnimatedIcons);
    }
    let (glyph, variant) = if hovered {
        (animated.motion, "motion")
    } else {
        (animated.rest, "rest")
    };
    // Swapping glyphs remounts the element, so it must not fade in: that flickers on every hover.
    let generation = run.map_or(0, |run| run.generation);
    icon(glyph, size)
        .key(format!("{key}-{variant}-{}-{generation}", glyph.name))
        .color(color)
        .transition(Transition::none())
        .diagnostic_animation_source(MotionSource::AnimatedIcons)
}

fn download_glyph(
    key: &str,
    size: f32,
    color: Color,
    reduced: bool,
    pressed: bool,
    arrow: &'static Icon,
) -> El {
    let motion = if reduced {
        Spring::NONE
    } else {
        Spring::new(0.35, 0.3)
    };
    let tray = el()
        .key(format!("{key}-tray"))
        .size(size, size)
        .center()
        .child(icon(&DOWNLOAD_TRAY, size).color(color))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let arrow = el()
        .key(format!("{key}-arrow"))
        .size(size, size)
        .center()
        .child(icon(arrow, size).color(color))
        .offset(0.0, if pressed { 1.5 } else { 0.0 })
        .offset_motion(motion)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    el().key(format!("{key}-download"))
        .size(size, size)
        .child(tray)
        .child(arrow)
        .a11y_hidden()
        .transition(Transition::none())
}

// The glyphs below add small SMIL motions to their rest shapes and return to the same pose, so
// swapping them on hover is seamless.

static COPY_REST: Icon = Icon {
    name: "copy",
    view: 24.0,
    body: r#"<rect x="8" y="8" width="14" height="14" rx="2" ry="2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static COPY_MOTION: Icon = Icon {
    name: "copy-motion",
    view: 24.0,
    body: r#"<g><animateTransform attributeName="transform" type="translate" values="0 0;-3 -3;0 0" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/><rect x="8" y="8" width="14" height="14" rx="2" ry="2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g><g><animateTransform attributeName="transform" type="translate" values="0 0;3 3;0 0" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>"#,
};

pub(crate) static COPY: AnimatedIcon =
    AnimatedIcon::new(&COPY_REST, &COPY_MOTION, Duration::from_millis(400));

static PLUS_REST: Icon = Icon {
    name: "plus",
    view: 24.0,
    body: r#"<path d="M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M12 5v14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// A plus is symmetrical, so a half turn ends in the rest pose.
static PLUS_MOTION: Icon = Icon {
    name: "plus-motion",
    view: 24.0,
    body: r#"<g><animateTransform attributeName="transform" type="rotate" values="0 12 12;180 12 12" keyTimes="0;1" calcMode="spline" keySplines="0.4 0 0.2 1" dur="0.45s"/><path d="M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M12 5v14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>"#,
};

pub(crate) static PLUS: AnimatedIcon =
    AnimatedIcon::new(&PLUS_REST, &PLUS_MOTION, Duration::from_millis(450));

static HISTORY_REST: Icon = Icon {
    name: "history",
    view: 24.0,
    body: r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 3v5h5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><line x1="12" y1="12" x2="12" y2="7" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><line x1="12" y1="12" x2="16" y2="14" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

/// The hour hand turns once and the minute hand flicks back, as the clock is wound.
static HISTORY_MOTION: Icon = Icon {
    name: "history-motion",
    view: 24.0,
    body: r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 3v5h5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><g><animateTransform attributeName="transform" type="rotate" values="0 12 12;-360 12 12" keyTimes="0;1" calcMode="spline" keySplines="0.4 0 0.2 1" dur="0.6s"/><line x1="12" y1="12" x2="12" y2="7" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></g><g><animateTransform attributeName="transform" type="rotate" values="0 12 12;-45 12 12;0 12 12" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.5s"/><line x1="12" y1="12" x2="16" y2="14" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></g>"#,
};

pub(crate) static HISTORY: AnimatedIcon =
    AnimatedIcon::new(&HISTORY_REST, &HISTORY_MOTION, Duration::from_millis(600));

/// The arrow's shaft shortens and its head nudges toward the direction it points away from.
static BACK_REST: Icon = Icon {
    name: "back",
    view: 24.0,
    body: r#"<path d="m12 19-7-7 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><line x1="19" y1="12" x2="5" y2="12" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

static BACK_MOTION: Icon = Icon {
    name: "back-motion",
    view: 24.0,
    body: r#"<g><animateTransform attributeName="transform" type="translate" values="0 0;3 0;0 0" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/><path d="m12 19-7-7 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g><line x1="19" y1="12" x2="5" y2="12" stroke="currentColor" stroke-width="2" stroke-linecap="round"><animate attributeName="x2" values="5;10;5" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/></line>"#,
};

pub(crate) static BACK: AnimatedIcon =
    AnimatedIcon::new(&BACK_REST, &BACK_MOTION, Duration::from_millis(400));

static FORWARD_REST: Icon = Icon {
    name: "forward",
    view: 24.0,
    body: r#"<line x1="5" y1="12" x2="19" y2="12" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><path d="m12 5 7 7-7 7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static FORWARD_MOTION: Icon = Icon {
    name: "forward-motion",
    view: 24.0,
    body: r#"<line x1="5" y1="12" x2="19" y2="12" stroke="currentColor" stroke-width="2" stroke-linecap="round"><animate attributeName="x2" values="19;14;19" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/></line><g><animateTransform attributeName="transform" type="translate" values="0 0;-3 0;0 0" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.4s"/><path d="m12 5 7 7-7 7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>"#,
};

pub(crate) static FORWARD: AnimatedIcon =
    AnimatedIcon::new(&FORWARD_REST, &FORWARD_MOTION, Duration::from_millis(400));

static DOWNLOAD_TRAY: Icon = Icon {
    name: "download-tray",
    view: 16.0,
    body: r#"<g transform="scale(0.6666667)" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 14v3a3 3 0 0 0 3 3h10a3 3 0 0 0 3-3v-3"/></g>"#,
};

static DOWNLOAD_PRESSED: Icon = Icon {
    name: "download-pressed-arrow",
    view: 16.0,
    body: r#"<g transform="scale(0.6666667)" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3V15"/><path d="M7 10L12 15L17 10"/></g>"#,
};

pub(crate) static DOWNLOAD: AnimatedIcon = AnimatedIcon::with_pressed(
    &crate::ui::icons::DOWNLOAD,
    &crate::ui::icons::DOWNLOAD_MOTION,
    &DOWNLOAD_PRESSED,
    Duration::from_millis(500),
);

/// The heart beats twice-over: it swells, dips and settles. The motion glyph is drawn about the
/// heart's centre (8, 8) by translating the group to the centre and the path back out.
static HEART_REST: Icon = Icon {
    name: "heart",
    view: 16.0,
    body: r#"<path d="M8 13.25C8 13.25 2.25 9.9 2.25 6.1C2.25 4.2 3.7 2.75 5.4 2.75C6.6 2.75 7.5 3.45 8 4.3C8.5 3.45 9.4 2.75 10.6 2.75C12.3 2.75 13.75 4.2 13.75 6.1C13.75 9.9 8 13.25 8 13.25Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
};

static HEART_MOTION: Icon = Icon {
    name: "heart-motion",
    view: 16.0,
    body: r#"<g transform="translate(8 8)"><g><animateTransform attributeName="transform" type="scale" values="1;1.22;0.94;1" keyTimes="0;0.35;0.65;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1;0.4 0 0.2 1" dur="0.6s" additive="replace"/><path transform="translate(-8 -8)" d="M8 13.25C8 13.25 2.25 9.9 2.25 6.1C2.25 4.2 3.7 2.75 5.4 2.75C6.6 2.75 7.5 3.45 8 4.3C8.5 3.45 9.4 2.75 10.6 2.75C12.3 2.75 13.75 4.2 13.75 6.1C13.75 9.9 8 13.25 8 13.25Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/></g></g>"#,
};

pub(crate) static HEART: AnimatedIcon =
    AnimatedIcon::new(&HEART_REST, &HEART_MOTION, Duration::from_millis(600));

/// The close cross turns a quarter turn; a cross is symmetrical, so it settles in its rest pose.
static CLOSE_MOTION: Icon = Icon {
    name: "close-motion",
    view: 16.0,
    body: r#"<g><animateTransform attributeName="transform" type="rotate" values="0 8 8;90 8 8" keyTimes="0;1" calcMode="spline" keySplines="0.4 0 0.2 1" dur="0.3s"/><path d="M5 5L11 11M11 5L5 11" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></g>"#,
};

pub(crate) static CLOSE: AnimatedIcon = AnimatedIcon::new(
    &crate::ui::icons::CLOSE,
    &CLOSE_MOTION,
    Duration::from_millis(300),
);

/// Close Other Tabs: the kept tab is the front card and the others stack behind it. On hover the
/// stacked tabs slide under the kept one and fade out, one just after the other, then return.
static CLOSE_OTHERS_REST: Icon = Icon {
    name: "close-others",
    view: 24.0,
    body: r#"<rect x="3" y="8" width="11" height="12" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M7 5h9a2 2 0 0 1 2 2v7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="m16.5 2.5 4 4m0-4-4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CLOSE_OTHERS_MOTION: Icon = Icon {
    name: "close-others-motion",
    view: 24.0,
    body: r#"<rect x="3" y="8" width="11" height="12" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M7 5h9a2 2 0 0 1 2 2v7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><g><animateTransform attributeName="transform" type="rotate" values="0 18.5 4.5;90 18.5 4.5" keyTimes="0;1" calcMode="spline" keySplines="0.4 0 0.2 1" dur="0.3s"/><path d="m16.5 2.5 4 4m0-4-4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></g>"#,
};

pub(crate) static CLOSE_OTHERS: AnimatedIcon = AnimatedIcon::new(
    &CLOSE_OTHERS_REST,
    &CLOSE_OTHERS_MOTION,
    Duration::from_millis(300),
);

/// The divider between two panes sways once and settles.
static SPLIT_MOTION: Icon = Icon {
    name: "split-motion",
    view: 16.0,
    body: r#"<rect x="2.5" y="3.5" width="11" height="9" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.4"/><g><animateTransform attributeName="transform" type="translate" values="0 0;2 0;-1.5 0;0 0" keyTimes="0;0.4;0.7;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1;0.4 0 0.2 1" dur="0.5s"/><path d="M8 3.75V12.25" stroke="currentColor" stroke-width="1.4"/></g>"#,
};

pub(crate) static SPLIT: AnimatedIcon = AnimatedIcon::new(
    &crate::ui::icons::SPLIT_VIEW,
    &SPLIT_MOTION,
    Duration::from_millis(500),
);

/// The folder lifts and drops back, as if a file were tucked into it.
static FOLDER_MOTION: Icon = Icon {
    name: "folder-motion",
    view: 16.0,
    body: r#"<g><animateTransform attributeName="transform" type="translate" values="0 0;0 -1.5;0 0" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.45s"/><path d="M2.5 4.25C2.5 3.84 2.84 3.5 3.25 3.5H6L7.5 5H12.75C13.16 5 13.5 5.34 13.5 5.75V11.75C13.5 12.16 13.16 12.5 12.75 12.5H3.25C2.84 12.5 2.5 12.16 2.5 11.75Z" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/></g>"#,
};

pub(crate) static FOLDER: AnimatedIcon = AnimatedIcon::new(
    &crate::ui::icons::FOLDER,
    &FOLDER_MOTION,
    Duration::from_millis(450),
);

/// The two sliders' knobs slide past each other, as settings are tuned.
static SETTINGS_MOTION: Icon = Icon {
    name: "settings-motion",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M4.5 6H11M4.5 10H11" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="7" cy="6" r="1.25" fill="currentColor"><animate attributeName="cx" values="7;10;7" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.5s"/></circle><circle cx="9" cy="10" r="1.25" fill="currentColor"><animate attributeName="cx" values="9;6;9" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.4 0 0.2 1;0.4 0 0.2 1" dur="0.5s"/></circle>"#,
};

pub(crate) static SETTINGS: AnimatedIcon = AnimatedIcon::new(
    &crate::ui::icons::SITE_CONTROLS,
    &SETTINGS_MOTION,
    Duration::from_millis(500),
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_tracks_one_icon_and_ignores_leaves_of_others() {
        let mut slot = None;
        assert!(set_hovered(&mut slot, "reload", true));
        assert_eq!(slot.as_deref(), Some("reload"));
        // Entering the same owner again changes nothing.
        assert!(!set_hovered(&mut slot, "reload", true));
        // Leaving a different owner keeps the hovered one.
        assert!(!set_hovered(&mut slot, "other", false));
        assert_eq!(slot.as_deref(), Some("reload"));
        assert!(set_hovered(&mut slot, "reload", false));
        assert_eq!(slot, None);
    }

    #[test]
    fn two_owners_of_one_icon_hover_independently() {
        // The toolbar reload button and the Reload menu row share RELOAD; hovering one must not
        // play the other.
        let mut slot = None;
        assert!(set_hovered(&mut slot, "reload", true));
        assert!(set_hovered(&mut slot, "tab-context-item0", true));
        assert_eq!(slot.as_deref(), Some("tab-context-item0"));
        assert!(!set_hovered(&mut slot, "reload", false));
    }

    #[test]
    fn a_hover_exit_keeps_the_motion_glyph_until_its_run_finishes() {
        let run = Run {
            generation: 1,
            until: 0.52,
        };

        assert!(keep_run("reload", &run, 0.2, None, None));
        assert!(!keep_run("reload", &run, 0.53, None, None));
    }

    #[test]
    fn a_finished_run_stays_mounted_while_its_owner_is_still_active() {
        let run = Run {
            generation: 1,
            until: 0.52,
        };

        assert!(keep_run("reload", &run, 0.53, Some("reload"), None));
        assert!(keep_run("reload", &run, 0.53, None, Some("reload")));
    }

    #[test]
    fn motion_glyphs_animate_under_the_text_system() {
        use elaris_ui::text::{IconKind, TextSystem};

        // Rune classes an icon as animated only if its SMIL parses, so a typo in a motion body
        // would otherwise fail silently to a static icon.
        let mut text = TextSystem::new(&[], ("Inter", "Inter"));
        for motion in [
            &COPY_MOTION,
            &PLUS_MOTION,
            &HISTORY_MOTION,
            &BACK_MOTION,
            &FORWARD_MOTION,
            &crate::ui::icons::DOWNLOAD_MOTION,
            &HEART_MOTION,
            &CLOSE_MOTION,
            &CLOSE_OTHERS_MOTION,
            &SPLIT_MOTION,
            &FOLDER_MOTION,
            &SETTINGS_MOTION,
        ] {
            assert_eq!(
                text.icon_kind(motion),
                IconKind::AnimatedMono,
                "{}",
                motion.name
            );
        }
    }
}
