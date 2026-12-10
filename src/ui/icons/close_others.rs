// SPDX-License-Identifier: GPL-3.0-only

use super::icon;
use elaris_ui::Icon;

/// Closing every tab but one: the kept tab in front, the others stacked behind and crossed out.
pub(crate) static CLOSE_OTHERS: Icon = icon(
    "close-others",
    r#"<g transform="scale(0.6666667)" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="8" width="11" height="12" rx="2.2"/><path d="M7 5h9a2 2 0 0 1 2 2v7"/><path d="m16.5 2.5 4 4m0-4-4 4"/></g>"#,
);
