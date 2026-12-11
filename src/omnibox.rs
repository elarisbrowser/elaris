// SPDX-License-Identifier: GPL-3.0-only

//! Omnibox state, typed actions, and deterministic suggestions from local browser data.

use std::collections::{HashMap, HashSet};

use elaris_ui::TextEdit;

use crate::shortcuts::{self, Shortcut};
use crate::tab::{Tab, TabId};
use elaris_core::address::{self, Destination, SearchEngineRef};
use elaris_core::history::Entry as HistoryEntry;

const MAX_HISTORY_SUGGESTIONS: usize = 3;
const MAX_BOOKMARK_SUGGESTIONS: usize = 3;
/// How many bookmarks the bookmarks scope lists at once.
const MAX_BOOKMARK_SCOPE_RESULTS: usize = 50;
/// How many commands the command palette lists at once.
const MAX_COMMAND_RESULTS: usize = 50;
/// How much must be typed before a bookmarked site becomes the top hit, so one letter never
/// takes over Enter.
const MIN_TOP_HIT_LENGTH: usize = 2;

/// A bookmark as the omnibox matches it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BookmarkHint {
    pub(crate) title: String,
    pub(crate) url: String,
    /// The folders it sits in, such as "Bookmarks Bar News", which a query can name.
    pub(crate) folders: String,
}

/// How well a bookmark matches, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BookmarkMatch {
    /// Its site starts with the whole query: the top hit.
    Site,
    /// Its title starts with the query.
    Title,
    /// Every word starts a word of its title, site, address or folders.
    Words,
    /// The query appears somewhere in its address.
    Address,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Current,
    New,
}

/// What the omnibox searches: everything, only bookmarks, the browser's commands, or one search
/// engine.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    All,
    Bookmarks,
    /// The command palette: every browser action, run by name.
    Commands,
    /// The search engine whose keyword was typed ([`State::keyword`]).
    Engine,
}

impl Scope {
    /// Tab swaps everything and bookmarks; other scopes go back to everything.
    pub(crate) fn toggled(self) -> Scope {
        match self {
            Scope::All => Scope::Bookmarks,
            Scope::Bookmarks | Scope::Commands | Scope::Engine => Scope::All,
        }
    }
}

/// A site whose address starts with what was typed, completed inline after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Completion {
    /// The rest of the site's address, such as "ube.com/" after "yout".
    pub(crate) rest: String,
    /// The site's root, which Enter opens.
    pub(crate) url: String,
    /// Its home page's title, or else its address.
    pub(crate) title: String,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) open: bool,
    pub(crate) mode: Mode,
    pub(crate) scope: Scope,
    pub(crate) input: TextEdit,
    pub(crate) selected: usize,
    pub(crate) selection_moved: bool,
    /// The keyword that led to [`Scope::Engine`], as it was typed.
    keyword: String,
    /// That keyword's engine, which stays the one searched if the keyword moves.
    engine: SearchEngineRef,
    /// The input as typed, before any completion.
    typed: String,
    /// The site completing what was typed, its rest selected after the caret.
    completion: Option<Completion>,
    /// A completion taken as typed: Enter still opens its site until the text changes.
    accepted: Option<Completion>,
    /// The history search for what was typed is still running and may complete it, or complete
    /// it with a more visited site than the one shown.
    completion_pending: bool,
}

impl State {
    pub(crate) fn open(&mut self, query: &str, select_all: bool) {
        self.selection_moved = false;
        self.open = true;
        self.scope = Scope::All;
        self.input.replace_text(query.to_owned());
        if select_all {
            self.input.anchor = 0;
            self.input.focus = self.input.text.len();
        }
        self.selected = 0;
        self.typed = query.to_owned();
        self.completion = None;
        self.accepted = None;
        self.completion_pending = false;
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.completion = None;
        self.accepted = None;
        self.completion_pending = false;
    }

    /// Switches what is searched, from the top result. Bookmarks are searched for what was typed,
    /// without its completion. Leaving an engine puts its keyword back before the query, as an
    /// edit of its own, so the query's undo steps survive.
    pub(crate) fn set_scope(&mut self, scope: Scope) {
        if self.completion().is_some() {
            self.input.insert("");
        }
        self.completion = None;
        self.accepted = None;
        self.completion_pending = false;
        if self.scope == Scope::Engine && scope != Scope::Engine {
            let keyword = std::mem::take(&mut self.keyword) + " ";
            let (anchor, focus) = (self.input.anchor, self.input.focus);
            self.input.undo_group(|input| {
                input.set_caret(0);
                input.insert(&keyword);
                input.set_selection(keyword.len() + anchor, keyword.len() + focus);
            });
        }
        self.typed = self.input.text.clone();
        self.scope = scope;
        self.selected = 0;
        self.selection_moved = false;
    }

    /// Where the text splits into a keyword and a query: the bytes before its first space, and
    /// where the query after that space starts. Only an edit that put that space there splits it,
    /// however it came (typed, pasted, committed by an input method or redone), so deleting
    /// up to a space, or editing text that already had one, searches nothing.
    pub(crate) fn keyword_split(&self) -> Option<(usize, usize)> {
        if self.scope != Scope::All || self.input.is_composing() {
            return None;
        }
        let text = &self.input.text;
        // Japanese and Chinese input methods type the wide space.
        let at = text.find([' ', '\u{3000}'])?;
        let after = at + text[at..].chars().next()?.len_utf8();
        let (start, end) = inserted(&self.typed, text);
        (start <= at && after <= end).then_some((at, after))
    }

    /// Searches the text after the keyword that ends at `at` with `engine`, the query starting
    /// at `after`, as [`Self::keyword_split`] gives them. The caret and selection stay on the
    /// same text.
    pub(crate) fn enter_engine(&mut self, (at, after): (usize, usize), engine: SearchEngineRef) {
        let keyword = self.input.text[..at].to_owned();
        let query = self.input.text[after..].to_owned();
        let anchor = self.input.anchor.saturating_sub(after);
        let focus = self.input.focus.saturating_sub(after);
        self.set_scope(Scope::Engine);
        self.keyword = keyword;
        self.engine = engine;
        self.input.replace_text(query.clone());
        self.input.set_selection(anchor, focus);
        self.typed = query;
    }

    pub(crate) fn keyword(&self) -> &str {
        &self.keyword
    }

    /// The engine being searched, in [`Scope::Engine`].
    pub(crate) fn engine(&self) -> Option<&SearchEngineRef> {
        (self.scope == Scope::Engine).then_some(&self.engine)
    }

    /// Whether Enter opens the selected result: once something is typed or the selection moved.
    /// An empty field's first result only suggests, so the highlight waits for this too.
    pub(crate) fn armed(&self) -> bool {
        !self.input.text.trim().is_empty() || self.selection_moved
    }

    /// The inline completion, while its rest is still selected after what was typed. Moving the
    /// caret accepts it as typed text.
    pub(crate) fn completion(&self) -> Option<&Completion> {
        let len = self.input.text.len();
        self.completion
            .as_ref()
            .filter(|_| self.input.range() == (self.typed.len(), len))
    }

    /// Takes a completion whose selection has moved, as a click or arrow key does, as typed, so
    /// deleting from it afterwards doesn't complete it again. Runs before each key the field takes.
    pub(crate) fn settle_completion(&mut self) {
        if self.completion.is_some() && self.completion().is_none() {
            self.accepted = self.completion.take();
            self.completion_pending = false;
            self.typed = self.input.text.clone();
        }
    }

    /// The site Enter opens for the text: the completion offered, or one accepted as typed, until
    /// the text changes. Its own address keeps the scheme and host history has, which retyping
    /// it as an address would not.
    pub(crate) fn site(&self) -> Option<&Completion> {
        // Any edit clears both, so a completion whose selection moved still matches the text.
        self.completion.as_ref().or(self.accepted.as_ref())
    }

    /// Accepts the inline completion as typed, with the caret after it, as Tab and → do.
    /// Reports whether there was one.
    pub(crate) fn accept_completion(&mut self) -> bool {
        if self.completion().is_none() {
            return false;
        }
        let len = self.input.text.len();
        self.input.set_caret(len);
        self.settle_completion();
        true
    }

    /// What the suggestions answer: what was typed, without its completion.
    pub(crate) fn query(&self) -> &str {
        match self.completion() {
            Some(_) => &self.typed,
            None => &self.input.text,
        }
    }

    /// Notes an edit of the input and reports whether it may complete: only typing that leaves
    /// the caret at the end does. Deleting never does, so a completion can be removed.
    pub(crate) fn note_edit(&mut self) -> bool {
        let len = self.input.text.len();
        let grew = len > self.typed.len();
        self.typed = self.input.text.clone();
        self.completion = None;
        self.accepted = None;
        self.completion_pending = false;
        grew && self.scope == Scope::All
            && self.input.range() == (len, len)
            && !self.input.is_composing()
    }

    /// Whether completion is waiting for a history search, with the input as it was: still as
    /// typed, or with its completion still selected. Once a result is picked with the keyboard or
    /// pointer, a late completion would move the rows under it, so none arrives.
    pub(crate) fn completion_pending(&self) -> bool {
        let len = self.input.text.len();
        self.completion_pending
            && !self.selection_moved
            && (self.completion().is_some()
                || (len == self.typed.len() && self.input.range() == (len, len)))
    }

    /// Completes the typed input with `completion`, selecting its rest so typing on replaces
    /// it. While `pending`, the history search for what was typed is still running: when it
    /// arrives with a more visited site, that replaces the completion shown. Finding none keeps
    /// the one shown.
    pub(crate) fn complete(&mut self, completion: Option<Completion>, pending: bool) {
        self.completion_pending = pending;
        let Some(completion) = completion else {
            return;
        };
        if self.completion().is_some() {
            if self.completion.as_ref() == Some(&completion) {
                return;
            }
            self.input.insert("");
        }
        let typed = self.typed.len();
        self.input.insert(&completion.rest);
        self.input.set_selection(typed, self.input.text.len());
        self.completion = Some(completion);
    }

    pub(crate) fn move_selection(&mut self, count: usize, direction: isize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        // Unarmed, nothing is highlighted yet, so Down lands on the first result.
        let from = if self.armed() || direction < 0 {
            self.selected as isize
        } else {
            -1
        };
        self.selection_moved = true;
        self.selected = (from + direction).rem_euclid(count as isize) as usize;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Navigate,
    Bookmarks,
    Recent,
    QuickActions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Glyph {
    Search,
    Page,
    History,
    Bookmark,
    NewTab,
    Reload,
    Close,
    Sidebar,
    Settings,
    Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Navigate(String),
    Search(String),
    SwitchTab(TabId),
    VisitRecent(String),
    NewTab,
    ReloadPage,
    CloseTab,
    ToggleSidebar,
    OpenSettings,
    OpenHistory,
    OpenBookmarks,
    /// A command palette entry: runs the browser shortcut as its key would.
    RunCommand(Shortcut),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Suggestion {
    pub(crate) section: Section,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) glyph: Glyph,
    pub(crate) action: Action,
}

/// A short list built only from the input, currently open tabs, bookmarks, and locally recorded
/// visits.
pub(crate) fn suggestions(
    query: &str,
    tabs: &[Tab],
    bookmarks: &[BookmarkHint],
    history: &[HistoryEntry],
    completion: Option<&Completion>,
    sidebar_collapsed: bool,
    search_engine: &str,
) -> Vec<Suggestion> {
    let query = query.trim();
    let mut suggestions = Vec::new();
    let open_urls: HashSet<&str> = tabs.iter().map(|tab| tab.url.as_str()).collect();
    let history_visits = visit_counts(history);

    if !query.is_empty()
        && let Ok(destination) = address::destination_for_input(query)
    {
        match destination {
            Destination::Url(url) => suggestions.push(Suggestion {
                section: Section::Navigate,
                title: format!("Open {}", query),
                detail: address::host_for_address(query).to_owned(),
                glyph: Glyph::Page,
                action: Action::Navigate(url),
            }),
            Destination::Search(query) => suggestions.push(Suggestion {
                section: Section::Navigate,
                title: query.clone(),
                detail: search_engine.to_owned(),
                glyph: Glyph::Search,
                action: Action::Search(query),
            }),
        }
    }

    let folded = query.to_ascii_lowercase();

    // Bookmarks come only for something typed, ahead of plain visits. A bookmark whose site
    // starts with what was typed is the top hit, so Enter opens it.
    let mut matching_bookmarks: Vec<_> = bookmarks
        .iter()
        .take(if query.is_empty() { 0 } else { bookmarks.len() })
        .filter(|bookmark| !open_urls.contains(bookmark.url.as_str()))
        .filter_map(|bookmark| {
            let score = bookmark_score(&folded, bookmark)?;
            let visits = history_visits
                .get(bookmark.url.as_str())
                .copied()
                .unwrap_or_default();
            Some((score, visits, bookmark))
        })
        .collect();
    matching_bookmarks.sort_by(|(left, left_visits, _), (right, right_visits, _)| {
        left.cmp(right).then_with(|| right_visits.cmp(left_visits))
    });
    matching_bookmarks.truncate(MAX_BOOKMARK_SUGGESTIONS);
    let shown_bookmarks: HashSet<&str> = matching_bookmarks
        .iter()
        .map(|(_, _, bookmark)| bookmark.url.as_str())
        .collect();
    let suggestion = |bookmark: &BookmarkHint, section| Suggestion {
        section,
        title: if bookmark.title.is_empty() {
            bookmark.url.clone()
        } else {
            bookmark.title.clone()
        },
        detail: site_detail(&bookmark.title, &bookmark.url),
        glyph: Glyph::Bookmark,
        action: Action::VisitRecent(bookmark.url.clone()),
    };
    let mut rest = matching_bookmarks.iter();
    if let Some((score, _, bookmark)) = matching_bookmarks.first()
        && *score == BookmarkMatch::Site
        && folded.chars().count() >= MIN_TOP_HIT_LENGTH
    {
        rest.next();
        let top = suggestion(bookmark, Section::Navigate);
        // A typed address that leads to the same page needs no second row.
        suggestions.retain(|existing| {
            !matches!(&existing.action, Action::Navigate(url) if same_page(url, &bookmark.url))
        });
        suggestions.insert(0, top);
    }
    suggestions.extend(rest.map(|(_, _, bookmark)| suggestion(bookmark, Section::Bookmarks)));

    let mut matching_history: Vec<_> = history
        .iter()
        .filter(|entry| !open_urls.contains(entry.url.as_str()))
        .filter(|entry| !shown_bookmarks.contains(entry.url.as_str()))
        .filter_map(|entry| {
            match_score(&folded, &entry.title, &entry.url).map(|score| (score, entry))
        })
        .collect();
    matching_history.sort_by(|(left_score, left), (right_score, right)| {
        left_score
            .cmp(right_score)
            .then_with(|| right.visit_count.cmp(&left.visit_count))
            .then_with(|| right.last_visited.cmp(&left.last_visited))
    });
    // Pages that read the same on the same site, like repeated searches, show once.
    let mut shown_pages = HashSet::new();
    suggestions.extend(
        matching_history
            .into_iter()
            .filter(|(_, entry)| {
                shown_pages.insert((
                    entry.title.to_lowercase(),
                    address::host_for_address(&entry.url),
                ))
            })
            .take(MAX_HISTORY_SUGGESTIONS)
            .map(|(_, entry)| Suggestion {
                section: Section::Recent,
                title: entry.title.clone(),
                detail: site_detail(&entry.title, &entry.url),
                glyph: Glyph::History,
                action: Action::VisitRecent(entry.url.clone()),
            }),
    );

    let actions = [
        (
            "New Tab",
            "Search or type a URL",
            Glyph::NewTab,
            Action::NewTab,
        ),
        (
            "Reload Page",
            "Reload the active page",
            Glyph::Reload,
            Action::ReloadPage,
        ),
        (
            "Close Tab",
            "Close the active tab",
            Glyph::Close,
            Action::CloseTab,
        ),
        (
            if sidebar_collapsed {
                "Show Sidebar"
            } else {
                "Hide Sidebar"
            },
            "Toggle the sidebar",
            Glyph::Sidebar,
            Action::ToggleSidebar,
        ),
        (
            "Settings",
            "Open the settings page",
            Glyph::Settings,
            Action::OpenSettings,
        ),
        (
            "History",
            "Open the history page",
            Glyph::History,
            Action::OpenHistory,
        ),
        (
            "Bookmarks",
            "Open the bookmarks page",
            Glyph::Bookmark,
            Action::OpenBookmarks,
        ),
    ];
    suggestions.extend(
        actions
            .into_iter()
            .filter(|(title, _, _, action)| {
                !query.is_empty()
                    && action_matches(&folded, title)
                    && (!tabs.is_empty()
                        || !matches!(action, Action::CloseTab | Action::ReloadPage))
            })
            .map(|(title, detail, glyph, action)| Suggestion {
                section: Section::QuickActions,
                title: title.to_owned(),
                detail: detail.to_owned(),
                glyph,
                action,
            }),
    );
    // The site completing what was typed leads, so Enter opens it; the search for what was
    // typed follows.
    if let Some(completion) = completion {
        suggestions.retain(|existing| {
            !matches!(&existing.action, Action::Navigate(url) | Action::VisitRecent(url)
                if same_page(url, &completion.url))
        });
        suggestions.insert(
            0,
            Suggestion {
                section: Section::Navigate,
                title: completion.title.clone(),
                detail: site_detail(&completion.title, &completion.url),
                glyph: Glyph::Page,
                action: Action::Navigate(completion.url.clone()),
            },
        );
    }
    suggestions.truncate(8);
    suggestions
}

/// The engine scope's only row: the search itself, once there is something to search for.
pub(crate) fn engine_suggestions(query: &str, search_engine: &str) -> Vec<Suggestion> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    vec![Suggestion {
        section: Section::Navigate,
        title: query.to_owned(),
        detail: search_engine.to_owned(),
        glyph: Glyph::Search,
        action: Action::Search(query.to_owned()),
    }]
}

/// Bookmarks alone, for the bookmarks scope: every one when nothing is typed, most visited
/// first, otherwise the best matches. An open bookmark switches to its tab.
pub(crate) fn bookmark_suggestions(
    query: &str,
    tabs: &[Tab],
    bookmarks: &[BookmarkHint],
    history: &[HistoryEntry],
) -> Vec<Suggestion> {
    let folded = query.trim().to_ascii_lowercase();
    let history_visits = visit_counts(history);
    let mut open_tabs: HashMap<&str, &Tab> = HashMap::with_capacity(tabs.len());
    for tab in tabs {
        open_tabs.entry(tab.url.as_str()).or_insert(tab);
    }
    let mut matching: Vec<_> = bookmarks
        .iter()
        .filter_map(|bookmark| {
            let score = if folded.is_empty() {
                BookmarkMatch::Site
            } else {
                bookmark_score(&folded, bookmark)?
            };
            let visits = history_visits
                .get(bookmark.url.as_str())
                .copied()
                .unwrap_or_default();
            Some((score, visits, bookmark.title.to_lowercase(), bookmark))
        })
        .collect();
    matching.sort_by(
        |(left, left_visits, left_title, _), (right, right_visits, right_title, _)| {
            left.cmp(right)
                .then_with(|| right_visits.cmp(left_visits))
                .then_with(|| left_title.cmp(right_title))
        },
    );
    matching
        .into_iter()
        .take(MAX_BOOKMARK_SCOPE_RESULTS)
        .map(|(_, _, _, bookmark)| {
            let host = address::host_for_address(&bookmark.url);
            let detail = match bookmark.folders.as_str() {
                "" => host.to_owned(),
                folders => format!("{folders} · {host}"),
            };
            let action = open_tabs.get(bookmark.url.as_str()).map_or_else(
                || Action::VisitRecent(bookmark.url.clone()),
                |tab| Action::SwitchTab(tab.id()),
            );
            Suggestion {
                section: Section::Bookmarks,
                title: if bookmark.title.is_empty() {
                    bookmark.url.clone()
                } else {
                    bookmark.title.clone()
                },
                detail,
                glyph: Glyph::Bookmark,
                action,
            }
        })
        .collect()
}

/// The command palette's rows: every shortcut the browser has, in Settings order when nothing is
/// typed, otherwise those whose title or group starts each typed word. Each shows its group and
/// its current key, so the palette also teaches the shortcuts.
pub(crate) fn command_suggestions(query: &str) -> Vec<Suggestion> {
    let folded = query.trim().to_ascii_lowercase();
    shortcuts::settings_list()
        .iter()
        .filter(|(group, _, title)| {
            folded.is_empty() || action_matches(&folded, &format!("{title} {group}"))
        })
        .take(MAX_COMMAND_RESULTS)
        .map(|&(group, shortcut, ref title)| Suggestion {
            section: Section::QuickActions,
            title: title.clone(),
            detail: match shortcut.hint() {
                Some(hint) => format!("{group} · {hint}"),
                None => group.to_owned(),
            },
            glyph: Glyph::Command,
            action: Action::RunCommand(shortcut),
        })
        .collect()
}

fn visit_counts(history: &[HistoryEntry]) -> HashMap<&str, u64> {
    let mut visits = HashMap::with_capacity(history.len());
    for entry in history {
        visits
            .entry(entry.url.as_str())
            .or_insert(entry.visit_count);
    }
    visits
}

fn site_detail(title: &str, url: &str) -> String {
    let host = address::host_for_address(url);
    if title.eq_ignore_ascii_case(host) {
        String::new()
    } else {
        host.to_owned()
    }
}

fn match_score(query: &str, title: &str, url: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let title = title.to_ascii_lowercase();
    let url_lower = url.to_ascii_lowercase();
    let domain = address::host_for_address(&url_lower);
    if title == query || domain == query {
        Some(0)
    } else if title.starts_with(query) || domain.starts_with(query) {
        Some(1)
    } else if title.contains(query) || domain.contains(query) {
        Some(2)
    } else if url_lower.contains(query) {
        Some(3)
    } else {
        None
    }
}

/// The byte range of `new` that an edit of `old` put there: what lies between the start and end
/// the two share. Empty when the edit only deleted.
fn inserted(old: &str, new: &str) -> (usize, usize) {
    fn shared(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
        a.zip(b)
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum()
    }
    let start = shared(old.chars(), new.chars());
    let end = shared(old[start..].chars().rev(), new[start..].chars().rev());
    (start, new.len() - end)
}

/// Whether `typed` could be the start of a site's address, long enough to complete.
pub(crate) fn completes(typed: &str) -> bool {
    typed.len() >= MIN_TOP_HIT_LENGTH
        && typed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
}

/// The site to complete `typed` to, inline: the most visited site in local history, bookmarks or
/// open tabs whose address starts with it, as "youtube.com/" completes "yout". Only the start of a site's
/// address completes, once [`MIN_TOP_HIT_LENGTH`] characters are typed, so one letter never takes
/// over Enter. A leading "www." is skipped unless typed.
pub(crate) fn site_completion<'a>(
    typed: &str,
    tabs: &[Tab],
    bookmarks: &[BookmarkHint],
    history: impl IntoIterator<Item = &'a HistoryEntry>,
) -> Option<Completion> {
    if !completes(typed) {
        return None;
    }
    let www = typed.len() >= 4 && typed.as_bytes()[..4].eq_ignore_ascii_case(b"www.");
    // Each site's origin, its visits across its pages, whether it is bookmarked or open in a
    // tab, and its home page's title.
    struct Site<'a> {
        origin: &'a str,
        visits: u64,
        saved: bool,
        title: Option<&'a str>,
    }
    let mut sites: HashMap<&str, Site> = HashMap::new();
    let mut seen = HashSet::new();
    let pages = history
        .into_iter()
        .map(|entry| {
            (
                entry.url.as_str(),
                entry.title.as_str(),
                entry.visit_count,
                false,
            )
        })
        .chain(
            bookmarks
                .iter()
                .map(|bookmark| (bookmark.url.as_str(), bookmark.title.as_str(), 0, true)),
        )
        .chain(
            tabs.iter()
                .map(|tab| (tab.url.as_str(), tab.title.as_str(), 0, true)),
        );
    for (url, title, visits, saved) in pages {
        let Some((scheme, rest)) = url.split_once("://") else {
            continue;
        };
        if !matches!(scheme, "http" | "https") || (!saved && !seen.insert(url)) {
            continue;
        }
        let path_at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..path_at];
        let shown = if www {
            authority
        } else {
            authority.strip_prefix("www.").unwrap_or(authority)
        };
        if authority.contains('@')
            || shown.len() < typed.len()
            || !shown.as_bytes()[..typed.len()].eq_ignore_ascii_case(typed.as_bytes())
        {
            continue;
        }
        let site = sites.entry(shown).or_insert(Site {
            origin: &url[..scheme.len() + 3 + path_at],
            visits: 0,
            saved: false,
            title: None,
        });
        site.visits += visits;
        site.saved |= saved;
        if site.title.is_none() && !title.is_empty() && matches!(&rest[path_at..], "" | "/") {
            site.title = Some(title);
        }
    }
    let (shown, site) = sites.into_iter().max_by(|(left, a), (right, b)| {
        (a.visits, a.saved)
            .cmp(&(b.visits, b.saved))
            .then_with(|| right.len().cmp(&left.len()))
            .then_with(|| right.cmp(left))
    })?;
    Some(Completion {
        rest: format!("{}/", &shown[typed.len()..]),
        url: format!("{}/", site.origin),
        title: site.title.unwrap_or(shown).to_owned(),
    })
}

/// Whether two addresses differ only by scheme, a leading "www." or a trailing slash.
fn same_page(left: &str, right: &str) -> bool {
    let page = |url: &str| {
        let url = url.to_ascii_lowercase();
        let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        let rest = rest.strip_prefix("www.").unwrap_or(rest);
        rest.trim_end_matches('/').to_owned()
    };
    page(left) == page(right)
}

/// How a bookmark matches the lower-cased query, if it does.
fn bookmark_score(query: &str, bookmark: &BookmarkHint) -> Option<BookmarkMatch> {
    let url = bookmark.url.to_ascii_lowercase();
    let host = address::host_for_address(&url);
    let site = host.strip_prefix("www.").unwrap_or(host);
    if !query.contains(' ') && (site.starts_with(query) || host.starts_with(query)) {
        return Some(BookmarkMatch::Site);
    }
    let title = bookmark.title.to_lowercase();
    if title.starts_with(query) {
        return Some(BookmarkMatch::Title);
    }
    let folders = bookmark.folders.to_lowercase();
    let fields = [title.as_str(), folders.as_str(), url.as_str()];
    if query.split_whitespace().all(|part| {
        fields.iter().any(|field| {
            field.contains(part)
                && field
                    .split(|ch: char| !ch.is_alphanumeric())
                    .any(|word| word.starts_with(part))
        })
    }) {
        return Some(BookmarkMatch::Words);
    }
    url.contains(query).then_some(BookmarkMatch::Address)
}

fn action_matches(query: &str, label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    query
        .split_whitespace()
        .all(|part| label.split_whitespace().any(|word| word.starts_with(part)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, title: &str, url: &str) -> Tab {
        let mut tab = Tab::new(TabId::from_raw(id), url.to_owned());
        tab.title = title.to_owned();
        tab
    }

    #[test]
    fn filters_recent_entries_to_real_recorded_visits() {
        let history = vec![
            HistoryEntry {
                url: "https://doc.rust-lang.org/book/".into(),
                title: "Rust Book".into(),
                last_visited: 2,
                visit_count: 1,
            },
            HistoryEntry {
                url: "https://example.com/".into(),
                title: "Example".into(),
                last_visited: 1,
                visit_count: 1,
            },
        ];
        let suggestions = suggestions("rust", &[], &[], &history, None, false, "DuckDuckGo");
        let recent: Vec<_> = suggestions
            .iter()
            .filter(|suggestion| suggestion.section == Section::Recent)
            .collect();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].title, "Rust Book");
    }

    fn hint(title: &str, url: &str, folders: &str) -> BookmarkHint {
        BookmarkHint {
            title: title.into(),
            url: url.into(),
            folders: folders.into(),
        }
    }

    fn visit(title: &str, url: &str, visit_count: u64) -> HistoryEntry {
        HistoryEntry {
            url: url.into(),
            title: title.into(),
            last_visited: 1,
            visit_count,
        }
    }

    fn find(query: &str, bookmarks: &[BookmarkHint], history: &[HistoryEntry]) -> Vec<Suggestion> {
        suggestions(query, &[], bookmarks, history, None, false, "DuckDuckGo")
    }

    #[test]
    fn the_bookmarks_scope_lists_only_bookmarks_and_filters_them() {
        let bookmarks = [
            hint("Rust Book", "https://doc.rust-lang.org/book/", "Reading"),
            hint("Example", "https://example.com/", ""),
        ];
        let history = [visit("Example", "https://example.com/", 5)];
        let all = bookmark_suggestions("", &[], &bookmarks, &history);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "Example");
        assert!(all.iter().all(|item| item.section == Section::Bookmarks));
        let found = bookmark_suggestions("reading", &[], &bookmarks, &history);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].detail, "Reading · doc.rust-lang.org");
        let tabs = [tab(3, "Example", "https://example.com/")];
        let open = bookmark_suggestions("exa", &tabs, &bookmarks, &[]);
        assert_eq!(open[0].action, Action::SwitchTab(TabId::from_raw(3)));
    }

    #[test]
    fn bookmarks_lead_history_for_typed_queries_and_hide_their_visits() {
        let bookmarks = [hint("Rust Book", "https://doc.rust-lang.org/book/", "")];
        let history = [
            visit("Rust Book", "https://doc.rust-lang.org/book/", 9),
            visit("Rust", "https://rust-lang.org/", 1),
        ];
        let found = find("rust", &bookmarks, &history);
        let sections: Vec<_> = found
            .iter()
            .filter(|s| matches!(s.section, Section::Bookmarks | Section::Recent))
            .map(|s| (s.section, s.title.as_str()))
            .collect();
        assert_eq!(
            sections,
            [(Section::Bookmarks, "Rust Book"), (Section::Recent, "Rust")]
        );
        assert!(
            find("", &bookmarks, &[])
                .iter()
                .all(|s| s.glyph != Glyph::Bookmark)
        );
    }

    #[test]
    fn a_bookmarked_site_that_starts_with_the_query_is_the_top_hit() {
        let bookmarks = [
            hint("GitHub", "https://www.github.com/", ""),
            hint("BBC News", "https://bbc.co.uk/news", ""),
        ];
        let top = &find("git", &bookmarks, &[])[0];
        assert_eq!(
            (top.section, top.glyph, &top.action),
            (
                Section::Navigate,
                Glyph::Bookmark,
                &Action::VisitRecent("https://www.github.com/".into())
            )
        );
        // A title word is a suggestion, not the top hit, so the search stays first.
        let news = find("news", &bookmarks, &[]);
        assert!(matches!(news[0].action, Action::Search(_)));
        assert!(
            news.iter()
                .any(|s| s.section == Section::Bookmarks && s.title == "BBC News")
        );
        // One letter never takes over Enter.
        assert!(matches!(
            find("g", &bookmarks, &[])[0].action,
            Action::Search(_)
        ));
        // A typed address that is the bookmark is listed once.
        let typed = find("github.com", &bookmarks, &[]);
        assert_eq!(typed[0].glyph, Glyph::Bookmark);
        assert!(
            !typed
                .iter()
                .any(|s| matches!(&s.action, Action::Navigate(url) if url.contains("github")))
        );
    }

    #[test]
    fn every_word_can_name_the_title_site_address_or_folders() {
        let bookmarks = [
            hint("Front page", "https://bbc.co.uk/", "Bookmarks Bar News"),
            hint("Recipes", "https://cooking.example/", "Other Bookmarks"),
        ];
        let found = find("news bbc", &bookmarks, &[]);
        let titles: Vec<_> = found
            .iter()
            .filter(|s| s.glyph == Glyph::Bookmark)
            .map(|s| s.title.as_str())
            .collect();
        assert_eq!(titles, ["Front page"]);
        assert!(
            find("news cooking", &bookmarks, &[])
                .iter()
                .all(|s| s.glyph != Glyph::Bookmark)
        );
    }

    #[test]
    fn equally_good_bookmarks_rank_by_visits() {
        let bookmarks = [
            hint("Docs one", "https://one.example/", "Docs"),
            hint("Docs two", "https://two.example/", "Docs"),
        ];
        let history = [visit("Docs two", "https://two.example/", 7)];
        let titles: Vec<_> = find("docs", &bookmarks, &history)
            .into_iter()
            .filter(|s| s.glyph == Glyph::Bookmark)
            .map(|s| s.title)
            .collect();
        assert_eq!(titles, ["Docs two", "Docs one"]);
    }

    #[test]
    fn history_search_matches_titles_domains_and_urls_with_title_matches_first() {
        let history = vec![
            HistoryEntry {
                url: "https://docs.example.org/book".into(),
                title: "Rust Book".into(),
                last_visited: 1,
                visit_count: 1,
            },
            HistoryEntry {
                url: "https://github.com/rust-lang/rust".into(),
                title: "Source repository".into(),
                last_visited: 2,
                visit_count: 1,
            },
        ];

        let rust = suggestions("rust", &[], &[], &history, None, false, "DuckDuckGo");
        let recent: Vec<_> = rust
            .iter()
            .filter(|suggestion| suggestion.section == Section::Recent)
            .collect();
        assert_eq!(recent[0].title, "Rust Book");
        assert_eq!(recent[1].title, "Source repository");

        let github = suggestions("github", &[], &[], &history, None, false, "DuckDuckGo");
        assert!(github.iter().any(|suggestion| {
            suggestion.section == Section::Recent
                && suggestion.action
                    == Action::VisitRecent("https://github.com/rust-lang/rust".into())
        }));
    }

    #[test]
    fn keyboard_selection_wraps_and_opening_selects_the_address() {
        let mut state = State::default();
        state.open("https://example.com", true);
        assert!(state.open);
        assert_eq!(state.input.anchor, 0);
        assert_eq!(state.input.focus, state.input.text.len());
        state.move_selection(3, -1);
        assert_eq!(state.selected, 2);
        state.move_selection(3, 1);
        assert_eq!(state.selected, 0);
        state.close();
        assert!(!state.open);
    }

    fn youtube_history() -> [HistoryEntry; 3] {
        [
            visit("A video", "https://www.youtube.com/watch?v=1", 40),
            visit("YouTube", "https://www.youtube.com/", 9),
            visit("Your bank", "https://yourbank.example/", 3),
        ]
    }

    #[test]
    fn a_typed_site_start_completes_to_its_most_visited_site() {
        let history = youtube_history();
        let completion = site_completion("yout", &[], &[], &history).unwrap();
        assert_eq!(completion.rest, "ube.com/");
        assert_eq!(completion.url, "https://www.youtube.com/");
        assert_eq!(completion.title, "YouTube");

        // Visits add up across a site's pages, so the busier site wins a shared start.
        let completion = site_completion("you", &[], &[], &history).unwrap();
        assert_eq!(completion.rest, "tube.com/");

        // Typing the leading "www." completes the address with it.
        let completion = site_completion("www.y", &[], &[], &history).unwrap();
        assert_eq!(completion.rest, "outube.com/");

        // A whole site still gains the slash that marks it as an address.
        let completion = site_completion("YouTube.com", &[], &[], &history).unwrap();
        assert_eq!(completion.rest, "/");
    }

    #[test]
    fn completion_needs_two_characters_of_a_site_address() {
        let history = youtube_history();
        for typed in [
            "y",
            "you tube",
            "youtube.com/watch",
            "https://you",
            "ü",
            "tube",
        ] {
            assert_eq!(site_completion(typed, &[], &[], &history), None, "{typed}");
        }
        let elsewhere = [visit("Files", "file:///home/youtube", 50)];
        assert_eq!(site_completion("you", &[], &[], &elsewhere), None);
    }

    #[test]
    fn bookmarks_and_local_ports_complete_too() {
        let bookmarks = [hint("Docs", "https://docs.rs/rune", "")];
        let completion = site_completion("doc", &[], &bookmarks, &[]).unwrap();
        assert_eq!(completion.rest, "s.rs/");
        assert_eq!(completion.url, "https://docs.rs/");
        // Only a home page names the site.
        assert_eq!(completion.title, "docs.rs");

        let history = [visit("Dev", "http://localhost:8080/app", 2)];
        let completion = site_completion("local", &[], &[], &history).unwrap();
        assert_eq!(completion.rest, "host:8080/");
        assert_eq!(completion.url, "http://localhost:8080/");
    }

    #[test]
    fn a_completed_site_leads_the_suggestions_before_the_search() {
        let history = youtube_history();
        let completion = site_completion("yout", &[], &[], &history).unwrap();
        let found = suggestions(
            "yout",
            &[],
            &[],
            &history,
            Some(&completion),
            false,
            "DuckDuckGo",
        );
        assert_eq!(
            found[0].action,
            Action::Navigate("https://www.youtube.com/".into())
        );
        assert_eq!(found[1].action, Action::Search("yout".into()));
        // The home page's own history row would only repeat the first.
        assert_eq!(
            found
                .iter()
                .filter(|suggestion| matches!(&suggestion.action,
                    Action::Navigate(url) | Action::VisitRecent(url)
                        if same_page(url, "https://www.youtube.com/")))
                .count(),
            1
        );
    }

    #[test]
    fn open_tabs_complete_like_bookmarks() {
        let tabs = [tab(1, "Discord", "https://discord.com/channels/@me")];
        let completion = site_completion("dis", &tabs, &[], &[]).unwrap();
        assert_eq!(completion.rest, "cord.com/");
        assert_eq!(completion.url, "https://discord.com/");
        // Visits still outrank a site that is only open.
        let history = [visit("Disco", "https://disco.example/", 2)];
        let completion = site_completion("dis", &tabs, &[], &history).unwrap();
        assert_eq!(completion.url, "https://disco.example/");
    }

    #[test]
    fn an_accepted_completion_is_typed_text_and_deleting_from_it_never_refills() {
        let history = youtube_history();
        let mut state = State::default();
        state.open("", false);
        state.input.insert("yo");
        assert!(state.note_edit());
        state.complete(site_completion("yo", &[], &[], &history), false);

        assert!(state.accept_completion());
        assert_eq!(state.input.text, "youtube.com/");
        assert_eq!(state.input.range(), (12, 12));
        assert_eq!(state.query(), "youtube.com/");
        assert!(!state.accept_completion());

        // Backspace from the end deletes a character and completes nothing.
        state.input.set_selection(11, 12);
        state.input.insert("");
        assert!(!state.note_edit());
        assert_eq!(state.input.text, "youtube.com");

        // A click into a completion accepts it too, once the next key settles it.
        state.input.replace_text("yo".to_owned());
        state.input.set_caret(2);
        state.note_edit();
        state.input.insert("u");
        assert!(state.note_edit());
        state.complete(site_completion("you", &[], &[], &history), false);
        state.input.set_caret(5);
        state.settle_completion();
        state.input.set_selection(4, 5);
        state.input.insert("");
        assert!(!state.note_edit());
        assert_eq!(state.input.text, "youtbe.com/");
    }

    /// "dis" typed, completed with `first` while the history search may still change it.
    fn completing_dis(first: Option<Completion>, pending: bool) -> State {
        let mut state = State::default();
        state.open("", false);
        state.input.insert("dis");
        assert!(state.note_edit());
        state.complete(first, pending);
        state
    }

    #[test]
    fn a_more_visited_site_from_a_late_history_search_replaces_the_completion() {
        let bookmarks = [hint("Disco", "https://disco.example/", "")];
        let first = site_completion("dis", &[], &bookmarks, &[]);
        let mut state = completing_dis(first.clone(), true);
        assert_eq!(state.input.text, "disco.example/");
        assert!(state.completion_pending());

        // The same site again changes nothing.
        state.complete(first, true);
        assert_eq!(state.input.text, "disco.example/");

        let history = [visit("Discord", "https://discord.com/app", 30)];
        state.complete(site_completion("dis", &[], &bookmarks, &history), false);
        assert_eq!(state.input.text, "discord.com/");
        assert_eq!(state.input.range(), (3, 12));
        assert_eq!(state.query(), "dis");
        assert!(!state.completion_pending());

        // A search that finds nothing better keeps the completion shown.
        let mut state = completing_dis(site_completion("dis", &[], &bookmarks, &[]), true);
        state.complete(None, false);
        assert_eq!(state.input.text, "disco.example/");
    }

    #[test]
    fn a_late_completion_never_moves_the_rows_under_a_picked_result() {
        let mut state = completing_dis(None, true);
        assert!(state.completion_pending());
        state.move_selection(3, 1);
        assert!(!state.completion_pending());

        let bookmarks = [hint("Disco", "https://disco.example/", "")];
        let mut state = completing_dis(site_completion("dis", &[], &bookmarks, &[]), true);
        state.move_selection(3, 1);
        assert!(!state.completion_pending());
    }

    #[test]
    fn an_accepted_completion_keeps_its_site_until_the_text_changes() {
        let history = [visit("Router", "http://router.example/", 5)];
        let mut state = State::default();
        state.open("", false);
        state.input.insert("rou");
        assert!(state.note_edit());
        state.complete(site_completion("rou", &[], &[], &history), false);
        assert!(state.accept_completion());
        assert_eq!(state.query(), "router.example/");
        assert_eq!(state.site().unwrap().url, "http://router.example/");

        // The site leads the suggestions in place of retyping its address as https.
        let found = suggestions(
            state.query(),
            &[],
            &[],
            &history,
            state.site(),
            false,
            "DuckDuckGo",
        );
        assert_eq!(
            found[0].action,
            Action::Navigate("http://router.example/".into())
        );
        assert!(!found.iter().any(|suggestion| matches!(&suggestion.action,
            Action::Navigate(url) if url.starts_with("https://router"))));

        state.input.set_selection(14, 15);
        state.input.insert("");
        state.note_edit();
        assert_eq!(state.site(), None);
    }

    #[test]
    fn typing_through_a_completion_keeps_it_and_deleting_removes_it() {
        let history = youtube_history();
        let mut state = State::default();
        state.open("", false);
        let type_text = |state: &mut State, text: &str| {
            state.input.insert(text);
            if state.note_edit() {
                let completion = site_completion(state.query(), &[], &[], &history);
                state.complete(completion, false);
            }
        };

        type_text(&mut state, "y");
        assert_eq!(state.input.text, "y");
        type_text(&mut state, "o");
        assert_eq!(state.input.text, "youtube.com/");
        assert_eq!(state.input.range(), (2, 12));
        assert_eq!(state.query(), "yo");

        // A matching letter replaces the selection and completes again.
        type_text(&mut state, "u");
        assert_eq!(state.input.text, "youtube.com/");
        assert_eq!(state.query(), "you");

        // Deleting removes the completion and doesn't bring it back.
        state.input.insert("");
        assert!(!state.note_edit());
        assert_eq!(state.input.text, "you");
        assert_eq!(state.completion(), None);

        // Moving the caret accepts a completion as typed.
        type_text(&mut state, "t");
        let end = state.input.text.len();
        state.input.set_caret(end);
        assert_eq!(state.completion(), None);
        assert_eq!(state.query(), "youtube.com/");

        // Searching bookmarks searches what was typed.
        state.input.replace_text("");
        state.open("", false);
        type_text(&mut state, "yo");
        assert!(state.completion().is_some());
        state.set_scope(Scope::Bookmarks);
        assert_eq!(state.input.text, "yo");
        assert_eq!(state.completion(), None);
    }

    #[test]
    fn page_actions_match_by_name() {
        for (query, expected) in [
            ("sett", Action::OpenSettings),
            ("hist", Action::OpenHistory),
            ("bookm", Action::OpenBookmarks),
        ] {
            let found = suggestions(query, &[], &[], &[], None, false, "DuckDuckGo");
            assert!(
                found.iter().any(|item| item.action == expected),
                "{query} should offer {expected:?}"
            );
        }
    }

    #[test]
    #[ignore = "ui_only timing probe, run with --nocapture"]
    fn ui_bookmark_timings() {
        let bookmarks: Vec<_> = (0..5000)
            .map(|i| BookmarkHint {
                title: format!("Reading list item {i}"),
                url: format!("https://example.com/articles/{i}"),
                folders: "Bookmarks Bar Reading".into(),
            })
            .collect();
        for query in ["rust", "list"] {
            let mut samples = Vec::new();
            for _ in 0..101 {
                let start = std::time::Instant::now();
                std::hint::black_box(suggestions(
                    query,
                    &[],
                    &bookmarks,
                    &[],
                    None,
                    false,
                    "DuckDuckGo",
                ));
                samples.push(start.elapsed());
            }
            samples.sort_unstable();
            eprintln!(
                "bookmark {query} median {:?} p95 {:?}",
                samples[50], samples[95]
            );
        }
    }
}
