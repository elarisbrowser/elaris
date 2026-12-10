// SPDX-License-Identifier: GPL-3.0-only

//! The blank native page opened by Elaris's New Tab action.

use elaris_ui::{El, el};

pub(super) fn view() -> El {
    el().key("new-tab-page").w_full().h_full()
}
