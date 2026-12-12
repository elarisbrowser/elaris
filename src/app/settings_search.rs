// SPDX-License-Identifier: GPL-3.0-only

//! Settings search: opening a result and the highlight it leaves on the row it found.

use std::time::Duration;

use elaris_ui::Tx;

use crate::ui::theme;

impl super::AppState {
    pub(crate) fn select_settings_category(&mut self, category: &'static str, tx: &mut Tx) {
        self.page_category = Some(category);
        self.settings_search.clear();
        self.settings_highlight = None;
        tx.animated();
    }

    /// Shows `category`, scrolls the row keyed `target` into view and highlights it briefly.
    /// The search box clears, so the page replaces the results.
    pub(crate) fn open_setting(&mut self, category: &'static str, target: String, tx: &mut Tx) {
        self.select_settings_category(category, tx);
        // A filter left on a list could hide the row the result points at.
        self.shortcut_filter.clear();
        self.site_filter.clear();
        tx.scroll_into_view(target.clone());
        self.settings_highlight = Some((target, tx.clock() + theme::SETTINGS_HIGHLIGHT_SECONDS));
        tx.wake_after(Duration::from_secs_f64(theme::SETTINGS_HIGHLIGHT_SECONDS));
    }

    /// Ends the highlight once it has shown long enough. Returns whether it changed.
    pub(crate) fn settle_settings_highlight(&mut self, clock: f64, tx: &mut Tx) -> bool {
        match &self.settings_highlight {
            Some((_, until)) if clock >= *until => {
                self.settings_highlight = None;
                tx.animated();
                true
            }
            _ => false,
        }
    }
}
