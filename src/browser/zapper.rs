// SPDX-License-Identifier: GPL-3.0-only

//! Choosing an element on a page to hide. Only the browser's own input starts, changes or confirms
//! a choice. The page's process answers questions about its elements, and nothing it sends is used
//! unless it answers the question just asked.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use elaris::ladybird::{Edit, Key, MouseKind};
use elaris_core::permissions::PermissionStore;
use elaris_core::zapper::{ElementTree, Selector, can_hide_on, site_rule};
use elaris_ui::Mods;

use super::{Browser, Command, TabId, ViewCommand};
use crate::engine::{TabUpdate, Update, ZapperCommand, ZapperUpdate};
use crate::input;

const PAGE_CHANGED: &str = "The page changed, so nothing was hidden";
const CANNOT_HIDE: &str = "This part of the page can't be hidden";

/// Shared by every window, as a tab can move between them.
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Zapper {
    tab: TabId,
    /// The one question to the page whose answer is still wanted.
    awaited: Option<u64>,
    /// Where the pointer was last, in device pixels.
    pointer: Option<[i32; 2]>,
    /// Something was typed on the page since the choice, so the undo key is the page's.
    typed: Cell<bool>,
    stage: Stage,
}

enum Stage {
    Pointing,
    Chosen(Choice),
    /// Hide was pressed, and the page is read again in case it changed.
    Confirming(Choice),
    /// The rule is being saved. The page has its input back from here on.
    Saving(String),
    Hidden(String),
    /// A private window's rule is being removed. It can still fail, so it is kept.
    Undoing(String),
}

/// Keep steps in both directions because finding a selector spends the tree's work budget.
struct Choice {
    tree: Box<ElementTree>,
    chosen: Step,
    narrower: Vec<Step>,
    wider: Vec<Step>,
}

struct Step {
    element: usize,
    selector: Selector,
}

impl Step {
    /// The smallest element that can be hidden, from `element` up.
    fn find(tree: &ElementTree, mut element: Option<usize>) -> Option<Self> {
        while let Some(index) = element {
            if let Some(selector) = tree.selector(index) {
                return Some(Self {
                    element: index,
                    selector,
                });
            }
            element = tree.parent(index);
        }
        None
    }
}

impl Choice {
    fn new(tree: Box<ElementTree>) -> Option<Self> {
        let chosen = Step::find(&tree, Some(tree.target()))?;
        let wider = Step::find(&tree, tree.parent(chosen.element));
        Some(Self {
            tree,
            chosen,
            narrower: Vec::new(),
            wider: wider.into_iter().collect(),
        })
    }

    fn node(&self) -> i64 {
        self.tree.node(self.chosen.element)
    }
}

/// What the zapper's bar shows.
#[derive(Debug, PartialEq)]
pub(crate) enum ZapperView {
    Pointing,
    Chosen {
        label: String,
        wider: bool,
        narrower: bool,
        /// Hide was pressed and is being carried out.
        busy: bool,
    },
    Hidden,
}

/// What the zapper needs from the app.
#[derive(Debug, PartialEq)]
pub(crate) enum ZapperOutcome {
    /// Save this rule, then call [`Browser::zap_saved`].
    Save(String),
    Message(&'static str),
}

impl Browser {
    /// Starts choosing an element on the page with the keyboard, or says why it can't.
    pub(crate) fn start_zapper(&mut self) -> Result<(), &'static str> {
        self.end_zapper();
        if self.engine.is_none() {
            return Err("Hiding elements needs the web engine");
        }
        let tab = self
            .input_page()
            .filter(|id| self.can_zap(*id))
            .ok_or("Elements can only be hidden on web pages")?;
        if !self.zapper_host(tab).is_some_and(|host| can_hide_on(&host)) {
            return Err("Elements can't be hidden on pages opened by IPv6 address");
        }
        // The page gets no release for a button held now, and no move when the pointer leaves.
        self.cancel_held_pointer();
        self.hover_page(tab, MouseKind::Leave, [0.0; 2], Mods::default());
        if let Some(page) = self.page_mut(tab) {
            page.page_cursor = elaris_ui::Cursor::Crosshair;
        }
        self.zapper = Some(Zapper {
            tab,
            awaited: None,
            pointer: None,
            typed: Cell::new(false),
            stage: Stage::Pointing,
        });
        self.send_zapper(tab, ZapperCommand::Start);
        Ok(())
    }

    /// Ends the zapper without saving anything and gives the page its input back.
    pub(crate) fn end_zapper(&mut self) -> bool {
        let Some(zapper) = self.zapper.take() else {
            return false;
        };
        if zapper.picking() {
            self.stop_picking(zapper.tab);
        }
        true
    }

    pub(crate) fn zapper_view(&self) -> Option<ZapperView> {
        let zapper = self.zapper.as_ref()?;
        Some(match &zapper.stage {
            Stage::Pointing => ZapperView::Pointing,
            Stage::Chosen(choice) | Stage::Confirming(choice) => {
                let busy = matches!(zapper.stage, Stage::Confirming(_));
                ZapperView::Chosen {
                    label: choice.tree.label(choice.chosen.element),
                    wider: !busy && !choice.wider.is_empty(),
                    narrower: !busy && !choice.narrower.is_empty(),
                    busy,
                }
            }
            Stage::Saving(_) => return None,
            Stage::Hidden(_) | Stage::Undoing(_) => ZapperView::Hidden,
        })
    }

    /// Whether the page's input goes to the zapper instead.
    pub(crate) fn zapping(&self, id: TabId) -> bool {
        self.zapper
            .as_ref()
            .is_some_and(|zapper| zapper.tab == id && zapper.picking())
    }

    /// Whether an element is being chosen in this window.
    pub(crate) fn zapper_picking(&self) -> bool {
        self.zapper.as_ref().is_some_and(Zapper::picking)
    }

    pub(crate) fn zap_wider(&mut self) {
        if let Some(choice) = self.zapper_choice()
            && let Some(wider) = choice.wider.pop()
        {
            if choice.wider.is_empty() {
                choice
                    .wider
                    .extend(Step::find(&choice.tree, choice.tree.parent(wider.element)));
            }
            let chosen = std::mem::replace(&mut choice.chosen, wider);
            choice.narrower.push(chosen);
            self.highlight_choice();
        }
    }

    pub(crate) fn zap_narrower(&mut self) {
        if let Some(choice) = self.zapper_choice()
            && let Some(narrower) = choice.narrower.pop()
        {
            let chosen = std::mem::replace(&mut choice.chosen, narrower);
            choice.wider.push(chosen);
            self.highlight_choice();
        }
    }

    /// Hides the chosen element, once a fresh look at the page shows it is still the same one.
    /// Does nothing while a newer click is unanswered, as that may be about to change the choice.
    pub(crate) fn zap(&mut self) {
        let Some(zapper) = self.zapper.as_mut().filter(|it| it.awaited.is_none()) else {
            return;
        };
        match std::mem::replace(&mut zapper.stage, Stage::Pointing) {
            Stage::Chosen(choice) => {
                let node = choice.node();
                zapper.stage = Stage::Confirming(choice);
                self.read_elements(node);
            }
            stage => zapper.stage = stage,
        }
    }

    /// The rule is in the filters, so the bar can offer to undo it.
    pub(crate) fn zap_saved(&mut self) {
        if let Some(zapper) = &mut self.zapper
            && let Stage::Saving(rule) = &mut zapper.stage
        {
            zapper.stage = Stage::Hidden(std::mem::take(rule));
        }
    }

    /// Takes back the hide the bar offers to undo. Returns the rule if the app has to remove it;
    /// a private window's rule is the engine's to remove.
    pub(crate) fn undo_zap(&mut self) -> Option<String> {
        let zapper = self.zapper.as_mut()?;
        let Stage::Hidden(rule) = &mut zapper.stage else {
            return None;
        };
        let rule = std::mem::take(rule);
        if self.private {
            zapper.stage = Stage::Undoing(rule.clone());
            let tab = zapper.tab;
            self.send_engine(Command::PrivateHideRule(tab, rule, false));
            return None;
        }
        self.zapper = None;
        Some(rule)
    }

    /// Whether the undo key takes back the hide rather than something typed on the page since.
    pub(crate) fn undo_key_zaps(&self) -> bool {
        self.zapper.as_ref().is_some_and(|zapper| {
            matches!(zapper.stage, Stage::Hidden(_) | Stage::Undoing(_)) && !zapper.typed.get()
        })
    }

    /// Notices when `command` changes the text of a field on the page.
    pub(super) fn zapper_sees_typing(&self, id: TabId, command: &ViewCommand) {
        let types = match command {
            ViewCommand::Edit(edit) => {
                matches!(edit, Edit::Cut | Edit::Paste(_) | Edit::Commit(_))
            }
            ViewCommand::Key(event) => {
                event.pressed
                    && matches!(
                        event.key,
                        Key::Character(_) | Key::Return | Key::Backspace | Key::Delete
                    )
            }
            _ => false,
        };
        if types
            && let Some(zapper) = &self.zapper
            && zapper.tab == id
            && !zapper.picking()
            && self.page(id).is_some_and(|page| page.ime_caret.is_some())
        {
            zapper.typed.set(true);
        }
    }

    pub(super) fn zapper_click(&mut self, point: [f32; 2]) {
        let point = self.device_point(point);
        if let Some(zapper) = &mut self.zapper
            && matches!(zapper.stage, Stage::Pointing | Stage::Chosen(_))
        {
            let request_id = zapper.ask();
            let tab = zapper.tab;
            self.send_zapper(tab, ZapperCommand::Pick { point, request_id });
        }
    }

    pub(super) fn zapper_hover(&mut self, point: [f32; 2]) {
        let point = self.device_point(point);
        if let Some(zapper) = &mut self.zapper {
            zapper.pointer = Some(point);
        }
        self.zapper_rehover();
    }

    /// Highlights what is under the pointer now, which scrolling changes without moving it.
    pub(super) fn zapper_rehover(&self) {
        if let Some(zapper) = &self.zapper
            && matches!(zapper.stage, Stage::Pointing)
            && let Some(point) = zapper.pointer
        {
            self.send_zapper(zapper.tab, ZapperCommand::Hover(point));
        }
    }

    /// Ends the zapper when `update` replaces or ends the page it is on.
    pub(super) fn zapper_sees(&mut self, update: &Update) -> bool {
        let gone = matches!(
            update,
            Update::Tab(
                id,
                TabUpdate::NavigationCommitted(_)
                    | TabUpdate::Crashed(Some(_))
                    | TabUpdate::Slept { kept: true, .. }
            ) if self.zapper.as_ref().is_some_and(|zapper| zapper.tab == *id)
        );
        gone && self.end_zapper()
    }

    /// Ends the zapper when its page is no longer the one with the keyboard, or is covered.
    pub(super) fn sync_zapper(&mut self) -> bool {
        let Some(tab) = self.zapper.as_ref().map(|zapper| zapper.tab) else {
            return false;
        };
        let stays = self.input_page() == Some(tab) && self.can_zap(tab);
        !stays && self.end_zapper()
    }

    pub(super) fn zapper_update(
        &mut self,
        id: TabId,
        update: ZapperUpdate,
    ) -> Option<ZapperOutcome> {
        let current = self.zapper.as_mut().filter(|zapper| zapper.tab == id);
        match update {
            ZapperUpdate::Picked(request, node) => {
                current?.awaited.take_if(|awaited| *awaited == request)?;
                // Without an element there, an earlier choice stays.
                if node != 0 {
                    self.read_elements(node);
                }
                None
            }
            ZapperUpdate::Elements(request, tree) => {
                current?.awaited.take_if(|awaited| *awaited == request)?;
                self.take_elements(id, tree)
            }
            ZapperUpdate::PrivateRule(rule, Ok(())) => {
                match &current?.stage {
                    Stage::Saving(saving) if *saving == rule => self.zap_saved(),
                    Stage::Undoing(undoing) if *undoing == rule => self.zapper = None,
                    _ => {}
                }
                None
            }
            ZapperUpdate::PrivateRule(rule, Err(error)) => {
                eprintln!("Elaris: could not change the private filters: {error}");
                match current.map(|zapper| &mut zapper.stage) {
                    Some(Stage::Saving(saving)) if *saving == rule => {
                        self.end_zapper();
                        return Some(ZapperOutcome::Message("The element could not be hidden"));
                    }
                    Some(stage) if matches!(&*stage, Stage::Undoing(undoing) if *undoing == rule) =>
                    {
                        *stage = Stage::Hidden(rule);
                    }
                    _ => {}
                }
                Some(ZapperOutcome::Message("The filter could not be changed"))
            }
            ZapperUpdate::Failed => {
                if !current?.picking() {
                    return None;
                }
                self.end_zapper();
                Some(ZapperOutcome::Message(
                    "Elements can't be hidden on this page right now",
                ))
            }
        }
    }

    fn take_elements(
        &mut self,
        id: TabId,
        tree: Option<Box<ElementTree>>,
    ) -> Option<ZapperOutcome> {
        // The site comes from the browser's record of the tab, never from the page's answer.
        let host = self.zapper_host(id);
        let zapper = self.zapper.as_mut()?;
        let Stage::Confirming(choice) = &zapper.stage else {
            let Some(choice) = tree.and_then(Choice::new) else {
                return Some(ZapperOutcome::Message(CANNOT_HIDE));
            };
            zapper.stage = Stage::Chosen(choice);
            self.highlight_choice();
            return None;
        };
        let selector = &choice.chosen.selector;
        let unchanged = tree.is_some_and(|tree| {
            tree.node(tree.target()) == choice.node() && tree.only_match(selector, tree.target())
        });
        let rule = host.and_then(|host| site_rule(&host, selector));
        let rule = match rule {
            Some(rule) if unchanged => rule,
            rule => {
                self.end_zapper();
                return Some(ZapperOutcome::Message(if rule.is_some() {
                    PAGE_CHANGED
                } else {
                    CANNOT_HIDE
                }));
            }
        };
        self.stop_picking(id);
        if let Some(zapper) = &mut self.zapper {
            zapper.stage = Stage::Saving(rule.clone());
        }
        if self.private {
            self.send_engine(Command::PrivateHideRule(id, rule, true));
            return None;
        }
        Some(ZapperOutcome::Save(rule))
    }

    fn stop_picking(&mut self, id: TabId) {
        self.send_zapper(id, ZapperCommand::Stop);
        if let Some(page) = self.page_mut(id) {
            page.clear_page_hover();
        }
    }

    fn can_zap(&self, id: TabId) -> bool {
        self.page(id).is_some_and(|page| {
            !page.is_internal()
                && !page.asleep
                && !page.web_fullscreen
                && page.crash.is_none()
                && page.error.is_none()
                && page.page_dialog.is_none()
        }) && self.zapper_host(id).is_some()
    }

    fn zapper_host(&self, id: TabId) -> Option<String> {
        PermissionStore::host(&self.page(id)?.committed_url)
    }

    /// The request whose answer the zapper waits for.
    #[cfg(test)]
    pub(crate) fn zapper_awaits(&self) -> Option<u64> {
        self.zapper.as_ref()?.awaited
    }

    fn zapper_choice(&mut self) -> Option<&mut Choice> {
        match &mut self.zapper.as_mut()?.stage {
            Stage::Chosen(choice) => Some(choice),
            _ => None,
        }
    }

    fn highlight_choice(&self) {
        if let Some(zapper) = &self.zapper
            && let Stage::Chosen(choice) = &zapper.stage
        {
            self.send_zapper(zapper.tab, ZapperCommand::Highlight(choice.node()));
        }
    }

    fn read_elements(&mut self, node: i64) {
        if let Some(zapper) = &mut self.zapper {
            let request_id = zapper.ask();
            let tab = zapper.tab;
            self.send_zapper(tab, ZapperCommand::Read { node, request_id });
        }
    }

    fn device_point(&self, point: [f32; 2]) -> [i32; 2] {
        point.map(|points| input::device(points, self.window.scale.get()))
    }

    /// Reaches the view even after its tab has left this window.
    fn send_zapper(&self, tab: TabId, command: ZapperCommand) {
        self.send_engine(Command::View(tab, ViewCommand::Zapper(command)));
    }
}

impl Zapper {
    /// A new question's ID. Only its answer is taken from here on.
    fn ask(&mut self) -> u64 {
        *self
            .awaited
            .insert(NEXT_REQUEST.fetch_add(1, Ordering::Relaxed))
    }

    fn picking(&self) -> bool {
        matches!(
            self.stage,
            Stage::Pointing | Stage::Chosen(_) | Stage::Confirming(_)
        )
    }
}
