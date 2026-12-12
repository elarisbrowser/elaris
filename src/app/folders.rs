// SPDX-License-Identifier: GPL-3.0-only

//! Folder actions behind the sidebar's folder rows and tab menu.

use elaris_ui::{PointerPress, TextEdit, Tx};

use super::AppState;
use crate::browser::folders::DEFAULT_FOLDER_NAME;
use crate::tab::{FolderId, Tab, TabId, TabSection};
use crate::ui::split_tabs;

/// The key of a folder's inline name field.
pub(crate) fn rename_key(folder: FolderId) -> String {
    format!("folder-name-{}", folder.raw())
}

impl AppState {
    /// The tabs that move with `tab`: its whole split when the split shares its section and
    /// folder.
    fn folder_unit(&self, tab: TabId) -> Vec<TabId> {
        self.browser
            .tab(tab)
            .and_then(|found| split_tabs::members(self, found.section(), tab))
            .unwrap_or_else(|| vec![tab])
    }

    /// Puts `tab`, with its split, in a new folder where it stands, then opens the folder's name
    /// field.
    pub(crate) fn new_folder_with_tab(&mut self, tab: TabId, tx: &mut Tx) {
        let unit = self.folder_unit(tab);
        if let Some(folder) = self.browser.create_folder(&unit, DEFAULT_FOLDER_NAME) {
            self.start_folder_rename(folder, tx);
        }
    }

    /// Opens `folder`'s inline name field with its name selected.
    pub(crate) fn start_folder_rename(&mut self, folder: FolderId, tx: &mut Tx) {
        let Some(name) = self.browser.folder(folder).map(|found| found.name.clone()) else {
            return;
        };
        let mut input = TextEdit::new(name);
        input.anchor = 0;
        input.focus = input.text.len();
        self.folder_name_input = input;
        self.renaming_folder = Some(folder);
        tx.focus(rename_key(folder), true);
    }

    /// Names the folder being renamed from its field. An empty name falls back to the default.
    pub(crate) fn commit_folder_rename(&mut self) {
        if let Some(folder) = self.renaming_folder.take() {
            self.browser
                .rename_folder(folder, &self.folder_name_input.text);
            self.folder_name_input = TextEdit::default();
        }
    }

    pub(crate) fn cancel_folder_rename(&mut self) {
        self.renaming_folder = None;
        self.folder_name_input = TextEdit::default();
    }

    /// Shows or hides `folder`'s tabs. Its tab or split on screen stays visible either way.
    pub(crate) fn toggle_folder(&mut self, folder: FolderId) {
        if let Some(collapsed) = self.browser.folder(folder).map(|found| found.collapsed) {
            self.browser.set_folder_collapsed(folder, !collapsed);
        }
    }

    /// Moves `tab`, with its split, to the end of `folder` in the same section.
    pub(crate) fn move_tab_into_folder(&mut self, tab: TabId, folder: FolderId) {
        let unit = self.folder_unit(tab);
        self.browser.move_into_folder(&unit, folder);
    }

    /// Takes `tab`, with its split, out of its folder to just past the folder's end.
    pub(crate) fn move_tab_out_of_folder(&mut self, tab: TabId) {
        let unit = self.folder_unit(tab);
        self.browser.move_out_of_folder(&unit);
    }

    /// Removes `folder`, keeping its tabs where they are.
    pub(crate) fn ungroup_folder(&mut self, folder: FolderId) {
        if self.renaming_folder == Some(folder) {
            self.cancel_folder_rename();
        }
        self.browser.ungroup_folder(folder);
    }

    /// The tabs of `section` that collapsed folders hide: all but the active tab and the split
    /// it shows in.
    pub(crate) fn tabs_hidden_by_folders(&self, section: TabSection) -> Vec<TabId> {
        let shown = self
            .browser
            .active_tab()
            .map(|active| self.folder_unit(active.id()))
            .unwrap_or_default();
        self.browser
            .section_tabs(section)
            .filter(|tab| {
                tab.folder()
                    .and_then(|folder| self.browser.folder(folder))
                    .is_some_and(|folder| folder.collapsed)
                    && !shown.contains(&tab.id())
            })
            .map(Tab::id)
            .collect()
    }

    /// Tells the tab drag which tabs collapsed folders hide, so drops count them without
    /// landing between them.
    pub(crate) fn sync_folder_hidden_tabs(&mut self) {
        for section in [TabSection::Pinned, TabSection::Regular] {
            let hidden = self.tabs_hidden_by_folders(section);
            self.tab_drag.set_hidden(section, hidden);
        }
    }

    /// Opens the menu for `folder`'s row.
    pub(crate) fn open_folder_menu(&mut self, folder: FolderId, point: PointerPress) {
        self.open_context_menu(None, point);
        self.context_folder = Some(folder);
    }

    /// The folder whose menu is open, if the sidebar menu belongs to one.
    pub(crate) fn context_folder(&self) -> Option<FolderId> {
        self.context_menu.and(self.context_folder)
    }
}
