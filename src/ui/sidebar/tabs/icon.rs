// SPDX-License-Identifier: GPL-3.0-only

//! The mark at the leading edge of a tab: its favicon, a static page glyph, a spinner, or a bed
//! while it sleeps, and the speaker button beside it while the tab plays sound.

use elaris_ui::{El, el, icon, row};

use crate::app::AppState;
use crate::tab::Tab;
use crate::ui::components::controls::icon_button_frame;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};
use elaris_core::internal::{InternalPage, InternalRoute};

pub(in crate::ui) fn tab_icon(
    state: &AppState,
    tab: &Tab,
    active: bool,
    size: f32,
    theme: &Theme,
) -> El {
    let color = if active { theme.text } else { theme.text_muted };
    if tab.asleep {
        return icon(&icons::BED, size).color(color).label("Sleeping");
    }
    if tab.loading {
        let mark = icon(&icons::LOADING, size).color(color).label("Loading");
        return if state.sidebar.hover.reduced.get() {
            mark
        } else {
            mark.looping(elaris_ui::LoopSpec::rotation(theme::LOADING_PERIOD))
        };
    }
    if let Some(favicon) = &tab.favicon {
        return el().size(size, size).center().pixels(favicon);
    }
    let glyph = match tab.internal {
        Some(InternalRoute::Page(InternalPage::History)) => &icons::HISTORY,
        Some(InternalRoute::Page(InternalPage::TaskManager)) => &icons::ACTIVITY,
        Some(InternalRoute::Page(InternalPage::Bookmarks)) => &icons::STAR,
        _ => &icons::PAGE,
    };
    icon(glyph, size).color(color)
}

/// What the button on a pinned tab that left its pinned page does.
pub(in crate::ui) const PINNED_RESET: &str = "Back to pinned page";

/// A pinned tab's mark once it leaves its pinned page, as in Zen: its icon in a button, then a
/// slash. Hovering the button shows the pinned page's icon, and pressing it goes back there.
/// `tooltip` names the button for a tab with no room to say it under its title.
pub(in crate::ui) fn pinned_reset(
    state: &AppState,
    tab: &Tab,
    active: bool,
    tooltip: bool,
    theme: &Theme,
) -> El {
    let id = tab.id();
    let hovered = state.sidebar.pinned_reset_hover == Some(id);
    let mark = match tab.pinned_favicon() {
        Some(favicon) if hovered => el().size(theme::ICON, theme::ICON).center().pixels(favicon),
        _ if hovered => icon(&icons::BACK, theme::ICON).color(theme.text),
        _ => tab_icon(state, tab, active, theme::ICON, theme),
    };
    let button = icon_button_frame(
        &format!("pinned-reset-{}", id.raw()),
        PINNED_RESET,
        theme::CLOSE_BUTTON,
        theme,
    )
    .help(if tooltip { PINNED_RESET } else { "" })
    // The icon stays where every other tab's sits.
    .ml((theme::ICON - theme::CLOSE_BUTTON) / 2.0)
    .hover(theme.hover)
    .child(mark)
    .on_press(move |state: &mut AppState| {
        state.sidebar.pinned_reset_hover = None;
        let _ = state.browser.reset_to_pinned_page(id);
    })
    .on_hover_change(move |state: &mut AppState, inside, tx| {
        let hover = &mut state.sidebar.pinned_reset_hover;
        if inside {
            *hover = Some(id);
        } else if *hover == Some(id) {
            *hover = None;
        }
        tx.animated();
    });
    let slash = pinned_slash(theme::PINNED_SLASH_HEIGHT, theme).ml(theme::PINNED_SLASH_GAP);
    // Hidden, not removed, so the title stays put.
    let slash = if hovered { slash.opacity(0.0) } else { slash };
    row().center_y().child(button).child(slash)
}

/// The slanted bar that marks a pinned tab away from its pinned page.
pub(in crate::ui) fn pinned_slash(height: f32, theme: &Theme) -> El {
    el().size(theme::PINNED_SLASH_WIDTH, height)
        .radius(theme::PINNED_SLASH_WIDTH / 2.0)
        .fill(theme.text_muted)
        .opacity(theme::PINNED_SLASH_OPACITY)
        .rotate(theme::PINNED_SLASH_ANGLE)
        .inert()
        .a11y_hidden()
}

/// `leading`, followed by a speaker button while the tab plays sound or is muted. Pressing it mutes
/// or unmutes the tab.
pub(in crate::ui) fn with_audio(leading: El, tab: &Tab, active: bool, theme: &Theme) -> El {
    if !tab.playing_audio && !tab.muted {
        return leading;
    }
    let id = tab.id();
    let (glyph, label) = if tab.muted {
        (&icons::MUTED, "Unmute tab")
    } else {
        (&icons::AUTOPLAY, "Mute tab")
    };
    let color = if active { theme.text } else { theme.text_muted };
    let button = icon_button_frame(
        &format!("audio-{}", id.raw()),
        label,
        theme::AUDIO_BUTTON,
        theme,
    )
    .hover(theme.hover)
    .child(icon(glyph, theme::AUDIO_ICON).color(color))
    .on_press(move |state: &mut AppState| state.browser.toggle_muted(id));
    row()
        .center_y()
        .gap(theme::AUDIO_GAP)
        .child(leading)
        .child(button)
}

/// Fades a sleeping tab, so the tabs still holding memory stand out.
pub(in crate::ui) fn dim_if_asleep(element: El, tab: &Tab) -> El {
    if tab.asleep {
        element.opacity(theme::ASLEEP_OPACITY)
    } else {
        element
    }
}
