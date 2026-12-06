// SPDX-License-Identifier: GPL-3.0-only

use super::{Browser, TabId};

pub(crate) const DIVIDER: f32 = 8.0;
const MIN_PANE: f32 = 240.0;
pub(crate) const MAX_PANES: usize = 64;

#[derive(Clone, Copy)]
pub(crate) struct Split {
    pub(crate) panes: [Option<TabId>; MAX_PANES],
    pub(crate) pane_count: usize,
    pub(crate) ratio: f32,
}

impl Split {
    /// The split's panes, empty ones included. A split never holds more than the Maximum panes
    /// limit: [`Browser::trim_splits`] turns the rest into normal tabs.
    pub(crate) fn panes(&self) -> &[Option<TabId>] {
        &self.panes[..self.pane_count.min(MAX_PANES)]
    }

    /// This split cut to its first `limit` tabs, without empty panes, and the tabs past them.
    /// The split is gone when fewer than two tabs remain.
    pub(crate) fn trimmed(&self, limit: usize) -> (Option<Self>, Vec<TabId>) {
        let Some(mut split) = self.compacted(None) else {
            return (None, Vec::new());
        };
        let limit = limit.min(split.pane_count);
        let leaving = split.panes[limit..split.pane_count]
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        split.pane_count = limit;
        (split.compacted(None), leaving)
    }

    pub(crate) fn tabs(&self) -> impl Iterator<Item = TabId> + '_ {
        self.panes().iter().flatten().copied()
    }

    pub(crate) fn contains(&self, id: TabId) -> bool {
        self.tabs().any(|tab| tab == id)
    }

    /// The split's tabs in order without `drop` or empty panes, while at least two remain.
    pub(crate) fn compacted(&self, drop: Option<TabId>) -> Option<Self> {
        let mut panes = [None; MAX_PANES];
        let mut pane_count = 0;
        for tab in self.tabs().filter(|tab| Some(*tab) != drop) {
            if !panes[..pane_count].contains(&Some(tab)) {
                panes[pane_count] = Some(tab);
                pane_count += 1;
            }
        }
        (pane_count >= 2).then_some(Self {
            panes,
            pane_count,
            ratio: self.ratio,
        })
    }
}

pub(crate) fn widths(width: f32, ratio: f32) -> [f32; 2] {
    let available = (width - DIVIDER).max(0.0);
    let min = MIN_PANE.min(available / 2.0);
    let left = (available * ratio).clamp(min, available - min);
    [left, available - left]
}

pub(crate) fn grid_cell_rect(rect: [f32; 4], count: usize, index: usize, ratio: f32) -> [f32; 4] {
    let columns = (count as f32).sqrt().ceil().max(1.0) as usize;
    let rows = count.div_ceil(columns).max(1);
    let [x, y, width, height] = rect;
    let row = index / columns;
    let row_columns = (count - row * columns).min(columns);
    let column = index % columns;
    let available = (width - DIVIDER * (row_columns - 1) as f32).max(0.0);
    let first = if row_columns == 1 {
        available
    } else {
        available * grid_first_share(row_columns, ratio)
    };
    let rest = (available - first) / row_columns.saturating_sub(1).max(1) as f32;
    let (offset, cell_width) = if column == 0 {
        (0.0, first)
    } else {
        (
            first + DIVIDER + (column - 1) as f32 * (rest + DIVIDER),
            rest,
        )
    };
    let cell_height = (height - DIVIDER * (rows.saturating_sub(1) as f32)) / rows as f32;
    [
        x + offset,
        y + row as f32 * (cell_height + DIVIDER),
        cell_width,
        cell_height,
    ]
}

// Keep the default ratio at equal widths for any number of columns.
pub(crate) fn grid_first_share(columns: usize, ratio: f32) -> f32 {
    let equal = 1.0 / columns as f32;
    (equal + ratio - 0.5).clamp(equal * 0.5, 1.0 - equal * 0.5)
}

pub(crate) fn target(rect: [f32; 4], point: [f32; 2], count: usize, ratio: f32) -> Option<usize> {
    (0..count).find(|index| {
        let [x, y, width, height] = grid_cell_rect(rect, count, *index, ratio);
        point[0] >= x && point[0] < x + width && point[1] >= y && point[1] < y + height
    })
}

impl Browser {
    /// Sets the Maximum panes limit and trims every split down to it.
    pub(crate) fn set_split_view_limit(&mut self, limit: usize) {
        if self.split_view_limit != limit {
            self.split_view_limit = limit;
            self.mark_session_changed();
            self.trim_splits();
        }
    }

    /// Makes every split fit the Maximum panes limit. Panes past it leave as normal tabs, placed
    /// right after the split's other tabs in their section, and a split left with one tab ends.
    /// An active tab that leaves the split on screen stays active and shows alone.
    pub(crate) fn trim_splits(&mut self) {
        let limit = self.split_view_limit.min(MAX_PANES);
        let mut groups = Vec::new();
        let mut trim = |split: Split| {
            if split.pane_count <= limit {
                return Some(split);
            }
            let (kept, leaving) = split.trimmed(limit);
            groups.push((split, leaving));
            kept
        };
        let active_was_shown = self.displayed_split().is_some();
        let current = self.split.take().and_then(&mut trim);
        let parked: Vec<_> = std::mem::take(&mut self.parked_splits)
            .into_iter()
            .filter_map(&mut trim)
            .collect();
        self.split = current;
        self.parked_splits = parked;
        if groups.is_empty() {
            return;
        }
        for (split, leaving) in groups {
            let mut anchor = split
                .tabs()
                .filter(|tab| !leaving.contains(tab))
                .max_by_key(|tab| self.tabs.iter().position(|other| other.id() == *tab));
            for tab in leaving {
                if let Some(after) = anchor
                    && self.place_after(tab, after)
                {
                    anchor = Some(tab);
                }
            }
        }
        if active_was_shown && self.displayed_split().is_none() {
            self.park_split();
        }
        self.mark_session_changed();
    }

    /// Moves `id` right after `after` when both sit in the same section. True when it moved.
    fn place_after(&mut self, id: TabId, after: TabId) -> bool {
        let Some(section) = self.tab(id).map(|tab| tab.section()) else {
            return false;
        };
        let Some(index) = self
            .section_tabs(section)
            .filter(|tab| tab.id() != id)
            .position(|tab| tab.id() == after)
        else {
            return false;
        };
        self.move_tab_to(id, section, index + 1).is_ok()
    }

    pub(crate) fn focused_side(&self) -> usize {
        self.displayed_split()
            .and_then(|split| split.panes().iter().position(|pane| *pane == self.active))
            .unwrap_or(0)
    }

    pub(crate) fn visible_tabs(&self) -> Vec<Option<TabId>> {
        self.displayed_split().map_or_else(
            || vec![self.active, None],
            |split| {
                let visible = split.panes();
                if visible.contains(&None) || visible.contains(&self.active) {
                    visible.to_vec()
                } else {
                    vec![self.active, None]
                }
            },
        )
    }

    pub(crate) fn displayed_split(&self) -> Option<Split> {
        self.split.filter(|split| {
            if self.fullscreen_tab().is_some() {
                return false;
            }
            let panes = split.panes();
            panes.contains(&None) || panes.contains(&self.active)
        })
    }

    pub(crate) fn begin_split(&mut self, id: TabId, side: usize) {
        if self.tab(id).is_none() {
            return;
        }
        self.park_split();
        self.release_parked(id);
        let mut panes = [None; MAX_PANES];
        let pane_count = 2;
        panes[side.min(pane_count - 1)] = Some(id);
        self.split = Some(Split {
            panes,
            pane_count,
            ratio: 0.5,
        });
        self.mark_session_changed();
        self.activate_tab(id);
    }

    pub(crate) fn place_split(&mut self, id: TabId, side: usize) {
        if self.tab(id).is_none() {
            return;
        }
        if self.displayed_split().is_none() {
            let Some(partner) = self.split_partner(id) else {
                self.activate_tab(id);
                return;
            };
            self.begin_split(partner, usize::from(side == 0));
        }
        if let Some(split) = &mut self.split {
            if side >= split.pane_count && side < self.split_view_limit.min(MAX_PANES) {
                split.pane_count = side + 1;
            }
            let side = side.min(split.pane_count.saturating_sub(1));
            if let Some(existing) = split.panes.iter().position(|pane| *pane == Some(id)) {
                split.panes.swap(existing, side);
            } else {
                split.panes[side] = Some(id);
            }
        }
        self.release_parked(id);
        self.mark_session_changed();
        self.activate_tab(id);
    }

    /// Split Left and Split Right on a split that is full on screen: moves `id` to its first or
    /// last pane, adding a pane below the Maximum panes limit and replacing that edge's page at it.
    /// Without a split on screen, `id` pairs with the page there as [`Self::place_split`] does.
    pub(crate) fn split_to_edge(&mut self, id: TabId, left: bool) {
        let limit = self.split_view_limit.min(MAX_PANES);
        let Some(split) = self.displayed_split() else {
            self.place_split(id, usize::from(!left));
            return;
        };
        let mut tabs: Vec<_> = split.tabs().filter(|tab| *tab != id).collect();
        if tabs.len() >= limit {
            if left {
                tabs.remove(0);
            } else {
                tabs.pop();
            }
        }
        if left {
            tabs.insert(0, id);
        } else {
            tabs.push(id);
        }
        let mut panes = [None; MAX_PANES];
        for (pane, tab) in panes.iter_mut().zip(&tabs) {
            *pane = Some(*tab);
        }
        self.split = Some(Split {
            panes,
            pane_count: tabs.len().min(MAX_PANES),
            ratio: split.ratio,
        });
        self.release_parked(id);
        self.mark_session_changed();
        self.activate_tab(id);
    }

    /// The tab a new split pairs with `id`: the page on screen, or the last one used when `id`
    /// is that page.
    pub(crate) fn split_partner(&self, id: TabId) -> Option<TabId> {
        self.recent_tabs().into_iter().find(|tab| *tab != id)
    }

    /// Opens the link a page menu was opened on in tab `source` in a new tab beside it in split
    /// view. The new tab loads the navigation Ladybird prepared, keeping its referrer and origin
    /// as a middle click does. A page outside the split on screen starts a split of its own.
    pub(crate) fn split_context_link(
        &mut self,
        source: TabId,
        url: String,
        request: u64,
    ) -> Option<TabId> {
        if !self.tab(source).is_some_and(|tab| !tab.is_internal())
            || elaris_core::internal::InternalRoute::is_internal_address(&url)
        {
            return None;
        }
        let in_split = self
            .displayed_split()
            .is_some_and(|split| split.contains(source));
        if !in_split {
            self.begin_split(source, 0);
        }
        let side = self.link_side(source);
        self.send(source, super::ViewCommand::PrepareContext(request));
        let tab = self.insert_tab(url);
        if let Some(page) = self.tab_mut(tab) {
            page.engine.pending_load = None;
        }
        self.send(tab, super::ViewCommand::LoadPrepared { source, request });
        self.place_split(tab, side);
        Some(tab)
    }

    /// The pane a page opened from `source` takes in the split on screen: an empty pane, else a
    /// new pane below the Maximum panes limit, else the neighbour of `source`, which stays.
    pub(crate) fn link_side(&self, source: TabId) -> usize {
        let limit = self.split_view_limit.min(MAX_PANES);
        self.displayed_split().map_or(1, |split| {
            let panes = split.panes();
            let at = panes.iter().position(|pane| *pane == Some(source));
            if let Some(empty) = panes.iter().position(Option::is_none) {
                empty
            } else if split.pane_count < limit {
                split.pane_count
            } else {
                match at {
                    Some(at) if at + 1 < panes.len() => at + 1,
                    Some(at) => at.saturating_sub(1),
                    None => 1,
                }
            }
        })
    }

    pub(crate) fn add_split_pane(&mut self) -> bool {
        let Some(split) = &mut self.split else {
            return false;
        };
        if split.pane_count >= self.split_view_limit.min(MAX_PANES) {
            return false;
        }
        split.pane_count += 1;
        self.mark_session_changed();
        true
    }

    pub(crate) fn cancel_split_picker(&mut self, side: usize) {
        let Some(split) = &mut self.split else { return };
        let count = split.panes().len();
        if split.panes().get(side) != Some(&None) {
            return;
        }
        if count == 2 {
            self.exit_split(None);
        } else {
            split.panes.copy_within(side + 1..split.pane_count, side);
            split.pane_count -= 1;
            split.panes[split.pane_count] = None;
            self.mark_session_changed();
        }
    }

    pub(crate) fn swap_split(&mut self) {
        if let Some(split) = &mut self.split {
            split.panes.swap(0, 1);
            self.mark_session_changed();
        }
    }

    /// Swaps the first two panes of the split holding `id`, on screen or put away.
    pub(crate) fn swap_split_of(&mut self, id: TabId) {
        let Some(split) = self
            .split
            .iter_mut()
            .chain(&mut self.parked_splits)
            .find(|split| split.contains(id))
        else {
            return;
        };
        split.panes.swap(0, 1);
        self.mark_session_changed();
    }

    /// Ends the split holding `id`, on screen or put away.
    pub(crate) fn exit_split_of(&mut self, id: TabId) {
        if self.split.is_some_and(|split| split.contains(id)) {
            self.exit_split(None);
        } else if let Some(index) = self
            .parked_splits
            .iter()
            .position(|split| split.contains(id))
        {
            self.parked_splits.remove(index);
            self.mark_session_changed();
        }
    }

    /// Takes `id` out of the split holding it. The split stays while two tabs remain. When `id`
    /// was the active page of the split on screen, the pane that takes its place becomes active;
    /// otherwise the active tab is kept.
    pub(crate) fn remove_from_split(&mut self, id: TabId) {
        self.release_parked(id);
        let Some(mut split) = self.split.filter(|split| split.contains(id)) else {
            return;
        };
        let shown = self.active == Some(id) && self.displayed_split().is_some();
        let count = split.pane_count.min(MAX_PANES);
        let at = split.panes[..count]
            .iter()
            .position(|pane| *pane == Some(id))
            .unwrap_or(0);
        split.panes.copy_within(at + 1..count, at);
        split.pane_count = count - 1;
        split.panes[split.pane_count] = None;
        let remaining = split.tabs().count();
        self.split = (remaining >= 2).then_some(split);
        self.mark_session_changed();
        if shown {
            let visible = split.panes();
            let next = visible
                .get(at.min(visible.len().saturating_sub(1)))
                .copied()
                .flatten()
                .or_else(|| split.tabs().next());
            if let Some(next) = next {
                self.activate_tab(next);
            }
        }
    }

    pub(crate) fn exit_split(&mut self, keep: Option<TabId>) {
        if self.split.take().is_some() {
            self.mark_session_changed();
        }
        if let Some(id) = keep {
            self.activate_tab(id);
        }
    }

    /// Puts the split away without its empty panes, to come back when one of its tabs is shown.
    pub(crate) fn park_split(&mut self) {
        if let Some(split) = self.split.take() {
            self.parked_splits.extend(split.compacted(None));
            self.mark_session_changed();
        }
    }

    /// Brings back the parked split that holds `id`, parking the split it replaces.
    pub(super) fn restore_parked_split(&mut self, id: TabId) {
        if self.split.is_some_and(|split| split.contains(id)) {
            return;
        }
        let Some(index) = self
            .parked_splits
            .iter()
            .position(|split| split.contains(id))
        else {
            return;
        };
        let split = self.parked_splits.remove(index);
        self.park_split();
        self.split = Some(split);
        self.mark_session_changed();
    }

    /// Takes `id` out of the parked splits, forgetting one it leaves with a single tab.
    pub(super) fn release_parked(&mut self, id: TabId) {
        let Some(index) = self
            .parked_splits
            .iter()
            .position(|split| split.contains(id))
        else {
            return;
        };
        match self.parked_splits[index].compacted(Some(id)) {
            Some(split) => self.parked_splits[index] = split,
            None => {
                self.parked_splits.remove(index);
            }
        }
        self.mark_session_changed();
    }

    /// Every split the window keeps: the current one, shown or not, then the parked ones.
    pub(crate) fn splits(&self) -> impl Iterator<Item = &Split> {
        self.split.iter().chain(&self.parked_splits)
    }

    /// The tabs split with `id`, itself included, in pane order; only `id` outside a split.
    pub(crate) fn split_members(&self, id: TabId) -> Vec<TabId> {
        self.splits()
            .find(|split| split.contains(id))
            .map_or_else(|| vec![id], |split| split.tabs().collect())
    }

    /// Moves the divider to `left`, within the panes' minimum widths. True when this move
    /// newly pinned the divider against one of those limits.
    pub(crate) fn resize_split(&mut self, left: f32) -> bool {
        let width = self.window.viewport[0];
        let Some(split) = &mut self.split else {
            return false;
        };
        let available = (width - DIVIDER).max(1.0);
        let clamped = widths(width, left / available)[0];
        let ratio = clamped / available;
        let arrived = clamped != left && ratio != split.ratio;
        let changed = ratio != split.ratio;
        split.ratio = ratio;
        if changed {
            self.mark_session_changed();
        }
        arrived
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_testing_checks_bounds_and_the_actual_divider() {
        let rect = [100.0, 10.0, 800.0, 400.0];
        assert_eq!(target(rect, [99.0, 10.0], 2, 0.5), None);
        assert_eq!(target(rect, [200.0, 200.0], 2, 0.5), Some(0));
        assert_eq!(target(rect, [700.0, 200.0], 2, 0.5), Some(1));
        assert_eq!(target(rect, [899.0, 410.0], 2, 0.5), None);
    }

    #[test]
    fn clamps_resize_and_shares_space_when_the_window_is_narrow() {
        assert_eq!(widths(1008.0, 0.0), [240.0, 760.0]);
        assert_eq!(widths(1008.0, 1.0), [760.0, 240.0]);
        assert_eq!(widths(408.0, 0.9), [200.0, 200.0]);
    }

    #[test]
    fn picker_cancellation_and_pane_removal_leave_tabs_open() {
        let mut browser = Browser::default();
        let first = browser.open_tab("one.example").unwrap();
        let second = browser.open_tab("two.example").unwrap();
        browser.begin_split(first, 1);
        assert_eq!(browser.visible_tabs(), [None, Some(first)]);
        browser.exit_split(None);
        assert_eq!(browser.visible_tabs(), [Some(first), None]);
        browser.begin_split(first, 1);
        browser.activate_tab(second);
        assert_eq!(browser.visible_tabs(), [Some(second), Some(first)]);
        browser.exit_split(Some(first));
        assert_eq!(browser.visible_tabs(), [Some(first), None]);
        assert_eq!(browser.tabs().len(), 2);
    }

    #[test]
    fn activating_another_tab_preserves_the_split_group() {
        let mut browser = Browser::default();
        let left = browser.open_tab("left.example").unwrap();
        let right = browser.open_tab("right.example").unwrap();
        let other = browser.open_tab("other.example").unwrap();
        browser.place_split(left, 0);
        browser.place_split(right, 1);

        browser.activate_tab(other);
        assert_eq!(browser.visible_tabs(), [Some(other), None]);
        assert_eq!(
            browser.split.map(|split| split.panes[..2].to_vec()),
            Some(vec![Some(left), Some(right)])
        );

        browser.activate_tab(right);
        assert_eq!(browser.visible_tabs(), [Some(left), Some(right)]);
        assert_eq!(browser.active_tab().map(|tab| tab.id()), Some(right));
    }

    #[test]
    fn swapping_preserves_the_group_when_another_tab_is_selected() {
        let mut browser = Browser::default();
        let first = browser.open_tab("one.example").unwrap();
        let second = browser.open_tab("two.example").unwrap();
        let third = browser.open_tab("three.example").unwrap();
        browser.place_split(second, 1);
        browser.place_split(first, 1);
        assert_eq!(browser.visible_tabs(), [Some(second), Some(first)]);
        assert_eq!(browser.focused_side(), 1);
        browser.swap_split();
        assert_eq!(browser.focused_side(), 0);
        browser.activate_tab(third);
        assert_eq!(browser.visible_tabs(), [Some(third), None]);
        assert!(browser.tab(first).is_some());
        browser.close_tab(third);
        assert_eq!(
            browser.split.map(|split| split.panes[..2].to_vec()),
            Some(vec![Some(first), Some(second)])
        );
        assert_eq!(browser.visible_tabs(), [Some(first), Some(second)]);
    }

    #[test]
    fn placing_the_page_on_screen_pairs_it_with_the_last_used_tab() {
        let mut browser = Browser::default();
        let first = browser.open_tab("one.example").unwrap();
        let second = browser.open_tab("two.example").unwrap();
        browser.open_tab("three.example").unwrap();
        browser.activate_tab(second);
        browser.activate_tab(first);
        browser.place_split(first, 1);
        assert_eq!(browser.visible_tabs(), [Some(second), Some(first)]);

        browser.exit_split(Some(first));
        browser.place_split(first, 0);
        assert_eq!(browser.visible_tabs(), [Some(first), Some(second)]);
    }

    #[test]
    fn a_new_split_parks_the_hidden_one_until_its_tab_is_shown() {
        let mut browser = Browser::default();
        let first = browser.open_tab("one.example").unwrap();
        let second = browser.open_tab("two.example").unwrap();
        let third = browser.open_tab("three.example").unwrap();
        let fourth = browser.open_tab("four.example").unwrap();
        browser.activate_tab(first);
        browser.place_split(second, 1);
        browser.activate_tab(third);
        browser.place_split(fourth, 1);
        assert_eq!(browser.visible_tabs(), [Some(third), Some(fourth)]);

        browser.activate_tab(first);
        assert_eq!(browser.visible_tabs(), [Some(first), Some(second)]);
        browser.activate_tab(fourth);
        assert_eq!(browser.visible_tabs(), [Some(third), Some(fourth)]);
        assert_eq!(browser.parked_splits.len(), 1);
    }

    #[test]
    fn a_tab_leaves_its_parked_split_when_closed_or_split_again() {
        let mut browser = Browser::default();
        let first = browser.open_tab("one.example").unwrap();
        let second = browser.open_tab("two.example").unwrap();
        let third = browser.open_tab("three.example").unwrap();
        browser.activate_tab(first);
        browser.place_split(second, 1);
        browser.park_split();
        browser.activate_tab(third);
        // Splitting a parked tab with another page takes it out of its old split.
        browser.place_split(first, 1);
        assert_eq!(browser.visible_tabs(), [Some(third), Some(first)]);
        assert!(browser.parked_splits.is_empty());
        browser.activate_tab(second);
        assert_eq!(browser.visible_tabs(), [Some(second), None]);

        // So does picking it for an open split picker.
        browser.place_split(first, 0);
        browser.park_split();
        browser.begin_split(third, 0);
        browser.activate_tab(second);
        assert_eq!(browser.visible_tabs(), [Some(third), Some(second)]);
        assert_eq!(browser.parked_splits.len(), 0);

        browser.park_split();
        browser.close_tab(second);
        assert!(browser.parked_splits.is_empty());
        browser.activate_tab(third);
        assert_eq!(browser.visible_tabs(), [Some(third), None]);
    }

    #[test]
    fn a_lone_tab_has_nothing_to_split_with() {
        let mut browser = Browser::default();
        let only = browser.open_tab("one.example").unwrap();
        browser.place_split(only, 1);
        assert!(browser.split.is_none());
        assert_eq!(browser.visible_tabs(), [Some(only), None]);
    }

    #[test]
    fn configured_split_limit_exposes_additional_grid_cells() {
        let mut browser = Browser {
            split_view_limit: 4,
            ..Browser::default()
        };
        let tabs: Vec<_> = [
            "one.example",
            "two.example",
            "three.example",
            "four.example",
        ]
        .into_iter()
        .map(|url| browser.open_tab(url).unwrap())
        .collect();
        browser.place_split(tabs[0], 0);
        browser.place_split(tabs[1], 1);
        assert_eq!(browser.visible_tabs().len(), 2);
        assert!(browser.add_split_pane());
        browser.place_split(tabs[2], 2);
        assert_eq!(browser.visible_tabs().len(), 3);
        assert!(browser.add_split_pane());
        browser.place_split(tabs[3], 3);
        assert!(!browser.add_split_pane());
        assert_eq!(
            browser.visible_tabs(),
            tabs.into_iter().map(Some).collect::<Vec<_>>()
        );
    }

    #[test]
    fn lowering_the_pane_limit_turns_the_last_panes_into_normal_tabs() {
        let mut browser = Browser {
            split_view_limit: 4,
            ..Browser::default()
        };
        let [a, b, x, c, d, e, f, g] = [
            "a.example",
            "b.example",
            "x.example",
            "c.example",
            "d.example",
            "e.example",
            "f.example",
            "g.example",
        ]
        .map(|url| browser.open_tab(url).unwrap());
        let split = |browser: &mut Browser, tabs: &[TabId]| {
            browser.activate_tab(tabs[0]);
            for (side, tab) in tabs.iter().enumerate().skip(1) {
                if side > 1 {
                    assert!(browser.add_split_pane());
                }
                browser.place_split(*tab, side);
            }
        };
        split(&mut browser, &[e, f, g]);
        browser.park_split();
        split(&mut browser, &[a, b, c, d]);
        browser.activate_tab(b);
        let revision = browser.session_revision();

        browser.set_split_view_limit(2);
        assert_eq!(browser.visible_tabs(), [Some(a), Some(b)]);
        assert_eq!(browser.active_tab().map(|tab| tab.id()), Some(b));
        assert_eq!(browser.parked_splits[0].tabs().collect::<Vec<_>>(), [e, f]);
        // The panes that left sit right after the split's other tabs.
        assert_eq!(
            browser
                .tabs()
                .iter()
                .map(|tab| tab.id())
                .collect::<Vec<_>>(),
            [a, b, c, d, x, e, f, g]
        );
        assert_ne!(browser.session_revision(), revision);

        // Raising the limit does not pull them back in.
        browser.set_split_view_limit(4);
        assert_eq!(browser.split.unwrap().tabs().collect::<Vec<_>>(), [a, b]);
        assert!(!browser.splits().any(|split| split.contains(g)));
    }

    #[test]
    fn an_active_tab_that_leaves_the_split_shows_alone() {
        let mut browser = Browser {
            split_view_limit: 3,
            ..Browser::default()
        };
        let [a, b, c] =
            ["a.example", "b.example", "c.example"].map(|url| browser.open_tab(url).unwrap());
        browser.activate_tab(a);
        browser.place_split(b, 1);
        assert!(browser.add_split_pane());
        browser.place_split(c, 2);

        browser.set_split_view_limit(2);
        assert_eq!(browser.active_tab().map(|tab| tab.id()), Some(c));
        assert_eq!(browser.visible_tabs(), [Some(c), None]);
        assert_eq!(
            browser
                .splits()
                .map(|split| split.tabs().collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            [vec![a, b]]
        );
        browser.activate_tab(a);
        assert_eq!(browser.visible_tabs(), [Some(a), Some(b)]);
    }

    #[test]
    fn grid_hit_testing_finds_each_cell_and_ignores_gaps() {
        let rect = [0.0, 0.0, 408.0, 408.0];
        assert_eq!(target(rect, [100.0, 100.0], 4, 0.5), Some(0));
        assert_eq!(target(rect, [300.0, 100.0], 4, 0.5), Some(1));
        assert_eq!(target(rect, [100.0, 300.0], 4, 0.5), Some(2));
        assert_eq!(target(rect, [300.0, 300.0], 4, 0.5), Some(3));
        assert_eq!(target(rect, [204.0, 100.0], 4, 0.5), None);
    }
}
