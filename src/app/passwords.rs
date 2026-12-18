// SPDX-License-Identifier: GPL-3.0-only

//! Saved logins for a window: its profile's password service, never in a private window.

use std::sync::Arc;

use super::AppState;
use crate::password_service::PasswordService;

impl AppState {
    /// This window's profile password service; `None` in a private window or without storage.
    #[expect(
        dead_code,
        reason = "login events and the settings page use it in later tasks"
    )]
    pub(crate) fn passwords(&self) -> Option<Arc<PasswordService>> {
        if self.browser.private {
            return None;
        }
        self.storage.as_ref()?;
        let profile = self._profile.as_ref()?;
        Some(profile.shared().passwords(profile.paths(), profile.id()))
    }
}
