// SPDX-License-Identifier: GPL-3.0-only

//! Drop geometry: where a pointer lands in the tab lists and which insertion slot that means.

use crate::tab::{Tab, TabId, TabSection};
use crate::ui::theme;

use super::TARGET_HYSTERESIS;
use super::geometry::{
    contains, favourite_columns, favourite_slot_rect, rect_before_pointer, section_index,
};
use super::state::TabDragState;
use super::types::TabDropTarget;

impl TabDragState {
    pub(crate) fn incoming_target(&self, tabs: &[Tab], point: [f32; 2]) -> Option<TabDropTarget> {
        let in_list = self.viewport.is_some_and(|rect| contains(rect, point));
        let section = if self.horizontal {
            self.section_at(point)?
        } else {
            match self.section_at(point) {
                Some(TabSection::Favourite) => TabSection::Favourite,
                Some(TabSection::Pinned) if in_list => TabSection::Pinned,
                _ if in_list
                    && self.section_rects[section_index(TabSection::Regular)]
                        .is_some_and(|rect| point[1] >= rect[1]) =>
                {
                    TabSection::Regular
                }
                _ => return None,
            }
        };
        let index = self.insertion_index(
            tabs,
            &[],
            section,
            point,
            self.incoming.map(|(_, target)| target),
        );
        Some(TabDropTarget { section, index })
    }

    pub(crate) fn target_rect(
        &self,
        tabs: &[Tab],
        dragged: &[TabId],
        target: TabDropTarget,
    ) -> [f32; 4] {
        if target.section == TabSection::Favourite
            && let Some(grid) = self.favourite_grid
        {
            let columns = favourite_columns(grid[2]);
            let starts = self.favourite_starts(tabs, dragged);
            let slot = starts
                .iter()
                .position(|start| *start >= target.index)
                .unwrap_or(starts.len());
            return favourite_slot_rect(grid, slot, starts.len() + 1, columns);
        }
        let items = tabs.iter().filter(|tab| tab.section() == target.section);
        let count = items.clone().count();
        if target.index < count {
            if let Some(tab) = items.clone().nth(target.index)
                && let Some(rect) = self.tab_rects.get(&tab.id())
            {
                return *rect;
            }
        } else if let Some(tab) = items.clone().next_back()
            && let Some(rect) = self.tab_rects.get(&tab.id())
        {
            if self.horizontal {
                return [
                    rect[0] + rect[2] + theme::TAB_GAP,
                    rect[1],
                    rect[2],
                    rect[3],
                ];
            }
            return [
                rect[0],
                rect[1] + rect[3] + theme::TAB_GAP,
                rect[2],
                rect[3],
            ];
        }
        let section = self.section_rects[section_index(target.section)].unwrap_or([0.0; 4]);
        if self.horizontal {
            let width = if target.section == TabSection::Regular {
                theme::HORIZONTAL_TAB_MIN
            } else {
                theme::HORIZONTAL_COMPACT_TAB
            };
            return [section[0], section[1], width, theme::HORIZONTAL_TAB_HEIGHT];
        }
        [
            section[0],
            section[1] + section[3] - theme::ROW_HEIGHT,
            section[2],
            theme::ROW_HEIGHT,
        ]
    }

    pub(super) fn section_at(&self, point: [f32; 2]) -> Option<TabSection> {
        // The strip's row, from the tabs' left edge: room past the last tab still ends the regular
        // tabs, so dropping there appends.
        if self.horizontal
            && !self.viewport.is_some_and(|[x, y, _, height]| {
                point[0] >= x && point[1] >= y && point[1] <= y + height
            })
        {
            return None;
        }
        if self
            .empty_favourite_area
            .is_some_and(|area| contains(area, point) && point[1] < area[1] + area[3])
        {
            return Some(TabSection::Favourite);
        }
        TabSection::ORDER
            .into_iter()
            .find(|section| {
                self.section_rects[section_index(*section)]
                    .is_some_and(|rect| contains(rect, point))
            })
            .or_else(|| {
                (self.horizontal
                    && self.section_rects[section_index(TabSection::Regular)]
                        .is_some_and(|rect| point[0] >= rect[0]))
                .then_some(TabSection::Regular)
            })
    }

    pub(super) fn insertion_index(
        &self,
        tabs: &[Tab],
        dragged: &[TabId],
        section: TabSection,
        pointer: [f32; 2],
        previous: Option<TabDropTarget>,
    ) -> usize {
        if section == TabSection::Favourite
            && let Some(grid) = self.favourite_grid
        {
            return self.favourite_insertion_index(tabs, dragged, pointer, previous, grid);
        }
        let mut index = 0;
        for tab in tabs
            .iter()
            .filter(|tab| tab.section() == section && !dragged.contains(&tab.id()))
        {
            let Some(rect) = self.tab_rects.get(&tab.id()) else {
                continue;
            };
            let moving_down =
                previous.is_some_and(|target| target.section == section && index >= target.index);
            let moving_up =
                previous.is_some_and(|target| target.section == section && index < target.index);
            let before = if self.horizontal {
                let hysteresis = if moving_down {
                    TARGET_HYSTERESIS
                } else if moving_up {
                    -TARGET_HYSTERESIS
                } else {
                    0.0
                };
                pointer[0] > rect[0] + rect[2] / 2.0 + hysteresis
            } else {
                rect_before_pointer(*rect, pointer, moving_down, moving_up)
            };
            if before {
                index += 1;
            } else {
                break;
            }
        }
        index
    }

    /// Where each favourite tile starts among the favourite tabs, leaving out `dragged`. A split
    /// the grid joins is one tile, placed where its first tab is.
    fn favourite_starts(&self, tabs: &[Tab], dragged: &[TabId]) -> Vec<usize> {
        let mut joined = Vec::new();
        let mut starts = Vec::new();
        for (index, tab) in tabs
            .iter()
            .filter(|tab| tab.section() == TabSection::Favourite && !dragged.contains(&tab.id()))
            .enumerate()
        {
            match self
                .favourite_splits
                .iter()
                .find(|split| split.contains(&tab.id()))
            {
                Some(split) if joined.contains(&split[0]) => {}
                Some(split) => {
                    joined.push(split[0]);
                    starts.push(index);
                }
                None => starts.push(index),
            }
        }
        starts
    }

    fn favourite_insertion_index(
        &self,
        tabs: &[Tab],
        dragged: &[TabId],
        pointer: [f32; 2],
        previous: Option<TabDropTarget>,
        grid: [f32; 4],
    ) -> usize {
        let starts = self.favourite_starts(tabs, dragged);
        let tab_count = tabs
            .iter()
            .filter(|tab| tab.section() == TabSection::Favourite && !dragged.contains(&tab.id()))
            .count();
        let index = |slot: usize| starts.get(slot).copied().unwrap_or(tab_count);
        let existing_count = starts.len();
        let final_count = existing_count + 1;
        let columns = favourite_columns(grid[2]);
        let center = |slot: usize| {
            let rect = favourite_slot_rect(grid, slot, final_count, columns);
            [rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0]
        };
        let distance = |slot: usize| {
            let [x, y] = center(slot);
            (pointer[0] - x).hypot(pointer[1] - y)
        };
        let closest = (0..=existing_count)
            .min_by(|left, right| distance(*left).total_cmp(&distance(*right)))
            .unwrap_or(0);

        if let Some(previous) = previous.filter(|target| target.section == TabSection::Favourite)
            && let Some(previous) = (0..=existing_count).find(|slot| index(*slot) == previous.index)
            && distance(previous) <= distance(closest) + 2.0 * TARGET_HYSTERESIS
        {
            return index(previous);
        }
        index(closest)
    }
}
