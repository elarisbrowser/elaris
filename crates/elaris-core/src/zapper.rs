// SPDX-License-Identifier: GPL-3.0-only

//! Turns an element the user picked on a page into a filter rule that hides it on that site.
//!
//! The element tree comes from the page's own process, so every value in it is untrusted. Names that go into a rule
//! as they are use a small safe alphabet, every other character is written as a CSS escape, and the finished line must
//! parse as one plain hide rule for one host.

use crate::settings::MAX_CUSTOM_CONTENT_BLOCKER_FILTERS_BYTES;
use adblock::filters::cosmetic::CosmeticFilterMask;
use adblock::lists::{ParseOptions, ParsedLine, parse_filter};
use serde::Deserialize;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Write};

const MAX_TREE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ELEMENTS: usize = 100_000;
const MAX_TOKEN_BYTES: usize = 64;
const MAX_VALUE_BYTES: usize = 128;
const MAX_RULE_BYTES: usize = 4096;
const MAX_LABEL_CHARS: usize = 40;
/// HTML parsers stop nesting at this depth too.
const MAX_DEPTH: usize = 512;
const MAX_CLASSES: usize = 8;
/// How much of the page may be compared with selectors, so that a page can't be built to freeze the browser.
/// Choosing an element took under 700,000 on the largest real pages tried, with 100,000 elements.
const MAX_WORK: usize = 3_000_000;
/// The part of [`MAX_WORK`] that looking for a name must leave, so that an element can still be found by position.
const POSITION_WORK: usize = MAX_WORK / 2;

/// Attributes that can name an element, best first.
const ATTRIBUTES: [&str; 8] = [
    "data-testid",
    "data-test-id",
    "name",
    "aria-label",
    "title",
    "alt",
    "src",
    "href",
];

/// Prefixes that CSS tools and frameworks put on names they generate.
const GENERATED_PREFIXES: [&str; 5] = ["css-", "sc-", "jsx-", "svelte-", "ember"];

/// Classes that come and go while a page is used.
const STATE_CLASSES: [&str; 9] = [
    "active", "open", "hover", "visible", "show", "hidden", "selected", "focus", "focused",
];

#[derive(Debug)]
struct Element {
    node: i64,
    parent: Option<usize>,
    name: String,
    attributes: BTreeMap<String, String>,
    /// Position among the siblings with the same name and namespace, from 1.
    nth: usize,
}

/// The elements of a page at one moment, parents before their children.
#[derive(Debug)]
pub struct ElementTree {
    elements: Vec<Element>,
    target: usize,
    /// What is left of [`MAX_WORK`].
    work: Cell<usize>,
}

#[derive(Deserialize)]
struct RawTree {
    target: usize,
    elements: Vec<RawElement>,
}

/// Node, parent, name, attributes, and the namespace of an element that isn't HTML.
#[derive(Deserialize)]
struct RawElement(
    i64,
    i64,
    String,
    BTreeMap<String, String>,
    #[serde(default)] Option<String>,
);

impl ElementTree {
    /// Reads the bridge's JSON. Returns `None` for anything malformed or too large.
    pub fn parse(json: &str) -> Option<Self> {
        if json.len() > MAX_TREE_BYTES {
            return None;
        }
        let raw: RawTree = serde_json::from_str(json).ok()?;
        if raw.target >= raw.elements.len() || raw.elements.len() > MAX_ELEMENTS {
            return None;
        }
        let mut siblings = HashMap::new();
        let mut elements = Vec::with_capacity(raw.elements.len());
        for (index, element) in raw.elements.into_iter().enumerate() {
            let RawElement(node, parent, name, attributes, namespace) = element;
            let parent = match parent {
                -1 => None,
                _ => Some(usize::try_from(parent).ok().filter(|it| *it < index)?),
            };
            let nth = siblings
                .entry((parent, name.clone(), namespace))
                .or_insert(0);
            *nth += 1;
            let nth = *nth;
            elements.push(Element {
                node,
                parent,
                name,
                attributes,
                nth,
            });
        }
        let depth = std::iter::successors(Some(raw.target), |it| elements[*it].parent)
            .take(MAX_DEPTH + 1)
            .count();
        (depth <= MAX_DEPTH).then_some(Self {
            elements,
            target: raw.target,
            work: Cell::new(MAX_WORK),
        })
    }

    /// The element the tree was read for.
    pub fn target(&self) -> usize {
        self.target
    }

    /// The engine's ID for an element.
    pub fn node(&self, index: usize) -> i64 {
        self.elements[index].node
    }

    /// The closest larger element that can be hidden.
    pub fn parent(&self, index: usize) -> Option<usize> {
        self.elements[index]
            .parent
            .filter(|parent| self.can_hide(*parent))
    }

    /// A short name for the element, such as `div.sidebar`.
    pub fn label(&self, index: usize) -> String {
        let element = &self.elements[index];
        let mut label = if is_tag(&element.name) {
            element.name.clone()
        } else {
            "element".to_owned()
        };
        if let Some(id) = element.stable_id() {
            label.push('#');
            label.push_str(id);
        } else {
            for class in element.stable_classes() {
                label.push('.');
                label.push_str(class);
            }
        }
        if label.len() > MAX_LABEL_CHARS {
            label.truncate(MAX_LABEL_CHARS - 1);
            label.push('\u{2026}');
        }
        label
    }

    /// A selector that matches this element and nothing else on the page.
    pub fn selector(&self, index: usize) -> Option<Selector> {
        if !self.can_hide(index) {
            return None;
        }
        if let Some(segment) = self.unique_segment(index) {
            return Some(Selector(vec![segment]));
        }

        let mut path = vec![self.elements[index].position(true)?];
        let mut current = index;
        loop {
            current = self.elements[current].parent?;
            if !self.can_hide(current) {
                path.push(Segment::tag(&self.elements[current].name)?);
                break;
            }
            if let Some(anchor) = self.unique_segment(current) {
                path.push(anchor);
                break;
            }
            path.push(self.elements[current].position(false)?);
        }
        path.reverse();
        let selector = Selector(path);
        self.only_match(&selector, index).then_some(selector)
    }

    /// Whether `selector` matches the element at `index` and nothing else. Also false once the page has taken too
    /// much work to compare.
    pub fn only_match(&self, selector: &Selector, index: usize) -> bool {
        self.only(&selector.0, index, 0)
    }

    /// As [`Self::only_match`], but gives up once no more than `reserve` of the work is left.
    fn only(&self, path: &[Segment], index: usize, reserve: usize) -> bool {
        (0..self.elements.len())
            .all(|it| self.work.get() > reserve && self.matches(path, it) == (it == index))
            && self.work.get() > reserve
    }

    /// Compares classes last, as they can be long and the rest of the path rules most elements out.
    fn matches(&self, path: &[Segment], index: usize) -> bool {
        let Some((segment, parents)) = path.split_last() else {
            return true;
        };
        let element = &self.elements[index];
        self.spend(1);
        segment.matches_all_but_classes(element)
            && (parents.is_empty()
                || element
                    .parent
                    .is_some_and(|parent| self.matches(parents, parent)))
            && segment.classes.iter().all(|class| {
                self.spend(element.class().len());
                element.classes().any(|it| it.eq_ignore_ascii_case(class))
            })
    }

    fn spend(&self, work: usize) {
        self.work.set(self.work.get().saturating_sub(work));
    }

    fn can_hide(&self, index: usize) -> bool {
        let element = &self.elements[index];
        element.parent.is_some()
            && !["html", "head", "body", "frameset"]
                .iter()
                .any(|name| element.name.eq_ignore_ascii_case(name))
    }

    fn unique_segment(&self, index: usize) -> Option<Segment> {
        let element = &self.elements[index];
        self.spend(element.class().len());
        if self.work.get() <= POSITION_WORK {
            return None;
        }
        element
            .names()
            .into_iter()
            .find(|segment| self.only(std::slice::from_ref(segment), index, POSITION_WORK))
    }
}

impl Element {
    fn class(&self) -> &str {
        self.attributes.get("class").map_or("", String::as_str)
    }

    fn classes(&self) -> impl Iterator<Item = &str> {
        self.class().split_ascii_whitespace()
    }

    fn stable_id(&self) -> Option<&str> {
        self.attributes
            .get("id")
            .map(String::as_str)
            .filter(|id| is_stable(id))
    }

    fn stable_classes(&self) -> impl Iterator<Item = &str> {
        self.classes()
            .filter(|class| {
                is_stable(class)
                    && !STATE_CLASSES.contains(class)
                    && !class.starts_with("is-")
                    && !class.starts_with("has-")
            })
            .take(MAX_CLASSES)
    }

    /// Ways to name the element without its position, best first.
    fn names(&self) -> Vec<Segment> {
        let mut names = Vec::new();
        if let Some(id) = self.stable_id() {
            names.push(Segment {
                id: Some(id.to_owned()),
                ..Segment::default()
            });
        }
        let Some(tag) = Segment::tag(&self.name) else {
            return names;
        };
        for name in ATTRIBUTES {
            let Some(value) = self.attributes.get(name) else {
                continue;
            };
            let link = matches!(name, "src" | "href");
            if value.trim().is_empty()
                || value.len() > MAX_VALUE_BYTES
                || value.chars().any(char::is_control)
                || (link && (value.contains('?') || value.starts_with('#')))
            {
                continue;
            }
            names.push(Segment {
                attribute: Some((name, value.clone())),
                ..tag.clone()
            });
        }
        let classes: Vec<_> = self.stable_classes().map(str::to_owned).collect();
        if !classes.is_empty() {
            names.push(Segment { classes, ..tag });
        }
        names
    }

    fn position(&self, with_classes: bool) -> Option<Segment> {
        let classes = if with_classes {
            self.stable_classes().map(str::to_owned).collect()
        } else {
            Vec::new()
        };
        Some(Segment {
            classes,
            nth: Some(self.nth),
            ..Segment::tag(&self.name)?
        })
    }
}

/// A CSS selector made of elements joined by `>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector(Vec<Segment>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Segment {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attribute: Option<(&'static str, String)>,
    nth: Option<usize>,
}

impl Segment {
    fn tag(name: &str) -> Option<Self> {
        is_tag(name).then(|| Self {
            tag: Some(name.to_owned()),
            ..Self::default()
        })
    }

    /// Ignores case, as tags do for HTML elements, and IDs and classes on pages in quirks mode.
    fn matches_all_but_classes(&self, element: &Element) -> bool {
        self.tag
            .as_ref()
            .is_none_or(|tag| tag.eq_ignore_ascii_case(&element.name))
            && self.nth.is_none_or(|nth| nth == element.nth)
            && self.id.as_ref().is_none_or(|id| {
                element
                    .attributes
                    .get("id")
                    .is_some_and(|it| it.eq_ignore_ascii_case(id))
            })
            && self
                .attribute
                .as_ref()
                .is_none_or(|(name, value)| element.attributes.get(*name) == Some(value))
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, segment) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(" > ")?;
            }
            segment.fmt(f)?;
        }
        Ok(())
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(tag) = &self.tag {
            f.write_str(tag)?;
        }
        if let Some(id) = &self.id {
            write!(f, "#{id}")?;
        }
        for class in &self.classes {
            write!(f, ".{class}")?;
        }
        if let Some((name, value)) = &self.attribute {
            write!(f, "[{name}=\"")?;
            for character in value.chars() {
                if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '/') {
                    f.write_char(character)?;
                } else {
                    write!(f, "\\{:06x}", u32::from(character))?;
                }
            }
            f.write_str("\"]")?;
        }
        if let Some(nth) = self.nth {
            write!(f, ":nth-of-type({nth})")?;
        }
        Ok(())
    }
}

fn is_tag(name: &str) -> bool {
    name.len() <= MAX_TOKEN_BYTES
        && name.starts_with(|it: char| it.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|it| it.is_ascii_alphanumeric() || it == b'-')
}

/// Whether an ID or class is safe to write as it is, and looks like a person chose it.
fn is_stable(token: &str) -> bool {
    let safe = token.len() <= MAX_TOKEN_BYTES
        && token.starts_with(|it: char| it.is_ascii_alphabetic() || it == '_')
        && token
            .bytes()
            .all(|it| it.is_ascii_alphanumeric() || matches!(it, b'-' | b'_'));
    safe && !GENERATED_PREFIXES
        .iter()
        .any(|prefix| token.starts_with(prefix))
        && !token
            .as_bytes()
            .windows(3)
            .any(|it| it.iter().all(u8::is_ascii_digit))
        && !token.split(['-', '_']).any(|part| {
            part.len() >= 5
                && part.bytes().any(|it| it.is_ascii_digit())
                && part.bytes().any(|it| it.is_ascii_alphabetic())
        })
}

/// Whether a rule can name `host`. Filters have no way to write an IPv6 address.
pub fn can_hide_on(host: &str) -> bool {
    !host.is_empty()
        && host.bytes().all(|it| {
            it.is_ascii_lowercase() || it.is_ascii_digit() || matches!(it, b'.' | b'-' | b'_')
        })
}

/// The filter line that hides `selector` on `host` and its subdomains.
pub fn site_rule(host: &str, selector: &Selector) -> Option<String> {
    let selector = selector.to_string();
    let rule = format!("{host}##{selector}");
    if !can_hide_on(host) || rule.len() > MAX_RULE_BYTES {
        return None;
    }
    let Ok(ParsedLine::Cosmetic(filter)) = parse_filter(&rule, false, ParseOptions::default())
    else {
        return None;
    };
    let hides_one_site = filter.mask.bits() == CosmeticFilterMask::NONE.bits()
        && filter.action.is_none()
        && filter.hostnames.as_ref().is_some_and(|it| it.len() == 1)
        && filter.entities.is_none()
        && filter.not_entities.is_none()
        && filter.not_hostnames.is_none()
        && filter.plain_css_selector() == Some(selector.as_str());
    hides_one_site.then_some(rule)
}

/// Whether `filters` has `rule` on a line of its own.
pub fn has_rule(filters: &str, rule: &str) -> bool {
    filters.lines().any(|line| line.trim() == rule)
}

/// Adds `rule` as the last line. Returns `None` if the filters would get too large.
pub fn add_rule(filters: &str, rule: &str) -> Option<String> {
    let mut filters = filters.to_owned();
    push_line(&mut filters, rule);
    (filters.len() <= MAX_CUSTOM_CONTENT_BLOCKER_FILTERS_BYTES).then_some(filters)
}

/// Removes the last line that is exactly `rule` and leaves everything else as it was.
pub fn remove_rule(filters: &str, rule: &str) -> String {
    without(filters, HashMap::from([(rule, 1)]))
}

/// Repeats on `draft` what changed in the filters between `opened` and `current`: rules removed since are dropped, and
/// new ones that the draft lacks become its last lines. Everything else in the draft stays as it was.
pub fn merge_filters(opened: &str, current: &str, draft: &str) -> String {
    if current == opened {
        return draft.to_owned();
    }
    if draft == opened {
        return current.to_owned();
    }
    let mut removed = HashMap::new();
    for line in rules(opened) {
        *removed.entry(line).or_insert(0) += 1;
    }
    let mut removed_in_draft = removed.clone();
    for line in rules(draft) {
        take_one(&mut removed_in_draft, line);
    }
    let added: Vec<_> = rules(current)
        .filter(|line| !take_one(&mut removed, line))
        .collect();
    for (line, count) in &mut removed {
        *count = count.saturating_sub(removed_in_draft[line]);
    }
    let mut merged = without(draft, removed);
    let kept: HashSet<_> = rules(draft).collect();
    for line in added.into_iter().filter(|line| !kept.contains(line)) {
        push_line(&mut merged, line);
    }
    merged
}

fn rules(filters: &str) -> impl Iterator<Item = &str> {
    filters
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn take_one(counts: &mut HashMap<&str, usize>, line: &str) -> bool {
    match counts.get_mut(line) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    }
}

fn push_line(filters: &mut String, line: &str) {
    if filters.is_empty() || filters.ends_with('\n') {
        filters.push_str(line);
        filters.push('\n');
    } else {
        filters.push('\n');
        filters.push_str(line);
    }
}

/// Removes as many of each line as `counts` says, the last ones first.
fn without(filters: &str, mut counts: HashMap<&str, usize>) -> String {
    let mut lines: Vec<_> = filters
        .split_inclusive('\n')
        .rev()
        .filter(|line| !take_one(&mut counts, line.trim()))
        .collect();
    lines.reverse();
    let mut kept = lines.concat();
    if !filters.ends_with('\n') && kept.ends_with('\n') {
        kept.pop();
        if kept.ends_with('\r') {
            kept.pop();
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use adblock::Engine;
    use adblock::lists::FilterSet;
    use adblock::url_parser::{ResolvesDomain, set_domain_resolver};
    use serde_json::{Value, json};

    /// Builds a tree from `[parent, name, attributes]` rows. Node IDs are 100 + index.
    fn tree(target: usize, rows: &[(i64, &str, Value)]) -> ElementTree {
        let elements: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(index, (parent, name, attributes))| {
                json!([100 + index, parent, name, attributes])
            })
            .collect();
        ElementTree::parse(&json!({ "target": target, "elements": elements }).to_string()).unwrap()
    }

    /// A page with one element under `body` at index 2.
    fn page(name: &str, attributes: Value) -> ElementTree {
        tree(
            2,
            &[
                (-1, "html", json!({})),
                (0, "body", json!({})),
                (1, name, attributes),
                (1, "div", json!({})),
            ],
        )
    }

    fn css(tree: &ElementTree) -> String {
        tree.selector(tree.target()).unwrap().to_string()
    }

    /// Takes the last two labels as the registered domain, which is right for the hosts used here.
    struct TwoLabels;

    impl ResolvesDomain for TwoLabels {
        fn get_host_domain(&self, host: &str) -> (usize, usize) {
            let dots: Vec<_> = host.rmatch_indices('.').map(|(index, _)| index).collect();
            (dots.get(1).map_or(0, |index| index + 1), host.len())
        }
    }

    fn hidden_on(rule: &str, url: &str) -> bool {
        // Fails when another test has set it already.
        let _ = set_domain_resolver(Box::new(TwoLabels));
        let mut filters = FilterSet::new(false);
        filters.add_filter_list(rule.to_owned(), ParseOptions::default());
        !Engine::new_with_filter_set(filters)
            .url_cosmetic_resources(url)
            .hide_selectors
            .is_empty()
    }

    #[test]
    fn names_an_element_by_what_is_least_likely_to_change() {
        assert_eq!(
            css(&page("div", json!({ "id": "promo", "class": "box" }))),
            "#promo"
        );
        assert_eq!(
            css(&page(
                "div",
                json!({ "id": "yui-12345", "data-testid": "promo" })
            )),
            "div[data-testid=\"promo\"]"
        );
        assert_eq!(
            css(&page("div", json!({ "class": "css-1x2y3 promo is-open" }))),
            "div.promo"
        );
        assert_eq!(
            css(&page("img", json!({ "alt": "", "src": "/ad.png?cache=1" }))),
            "body > img:nth-of-type(1)"
        );
    }

    #[test]
    fn repeated_elements_get_a_path_from_a_named_ancestor() {
        let tree = tree(
            5,
            &[
                (-1, "html", json!({})),
                (0, "body", json!({})),
                (1, "ul", json!({ "id": "feed" })),
                (2, "li", json!({ "class": "item" })),
                (2, "li", json!({ "class": "item" })),
                (4, "p", json!({})),
                (3, "p", json!({})),
            ],
        );
        assert_eq!(css(&tree), "#feed > li:nth-of-type(2) > p:nth-of-type(1)");
        let item = tree.parent(tree.target()).unwrap();
        let selector = tree.selector(item).unwrap();
        assert_eq!(selector.to_string(), "#feed > li.item:nth-of-type(2)");
        assert!(tree.only_match(&selector, item));
        assert!(!tree.only_match(&selector, tree.target()));
    }

    #[test]
    fn elements_whose_names_differ_in_case_are_counted_apart() {
        // An XHTML page. `DIV:nth-of-type(1)` could also be the first `div`.
        let rows = [
            (-1, "html", json!({})),
            (0, "body", json!({})),
            (1, "DIV", json!({})),
            (1, "div", json!({})),
            (1, "div", json!({})),
        ];
        assert!(tree(2, &rows).selector(2).is_none());
        assert_eq!(css(&tree(4, &rows)), "body > div:nth-of-type(2)");
    }

    #[test]
    fn elements_of_another_namespace_are_counted_apart() {
        let svg = "http://www.w3.org/2000/svg";
        let json = |target: usize| {
            json!({ "target": target, "elements": [
                [1, -1, "html", {}],
                [2, 0, "body", {}],
                [3, 1, "a", {}, svg],
                [4, 1, "a", {}],
                [5, 1, "a", {}],
                [6, 1, "a", {}, ""],
            ]})
            .to_string()
        };
        // `a:nth-of-type(1)` also matches the links of the other namespaces.
        for shared in [2, 3, 5] {
            let tree = ElementTree::parse(&json(shared)).unwrap();
            assert_eq!(tree.selector(shared), None);
        }
        assert_eq!(
            css(&ElementTree::parse(&json(4)).unwrap()),
            "body > a:nth-of-type(2)"
        );
    }

    #[test]
    fn duplicate_ids_are_not_used_alone() {
        let tree = tree(
            2,
            &[
                (-1, "html", json!({})),
                (0, "body", json!({})),
                (1, "div", json!({ "id": "promo" })),
                (1, "div", json!({ "id": "Promo" })),
            ],
        );
        assert_eq!(css(&tree), "body > div:nth-of-type(1)");
    }

    #[test]
    fn the_whole_page_cannot_be_hidden() {
        let tree = page("div", json!({ "id": "promo" }));
        assert!(tree.selector(0).is_none());
        assert!(tree.selector(1).is_none());
        assert!(tree.parent(2).is_none());
    }

    #[test]
    fn hostile_names_cannot_change_the_rule() {
        let attacks = [
            "x\nevil.com##body",
            "x\r\n||evil.com^",
            "x\"],body,[a=\"",
            "x:style(color:red)",
            "x:remove()",
            "x { remove: true; }",
            "+js(alert)",
            "x#@#body",
            "x\\",
            "x*/,body/*",
            "x\u{2028}body",
            "x, body",
            "\u{202e}x",
        ];
        for attack in attacks {
            for attribute in ["id", "class", "title", "data-testid", "href"] {
                let tree = page("div", json!({ attribute: attack }));
                let selector = tree.selector(2).unwrap();
                let rule = site_rule("example.com", &selector).unwrap();
                assert_eq!(rule.lines().count(), 1, "{rule}");
                assert!(rule.is_ascii(), "{rule}");
                assert!(!rule.contains(','), "{rule}");
                assert!(!rule.contains('{'), "{rule}");
                assert_eq!(rule.matches('#').count(), 2, "{rule}");
            }
            assert!(page(attack, json!({})).selector(2).is_none());
            assert!(page(attack, json!({})).label(2).starts_with("element"));
        }
    }

    #[test]
    fn attribute_values_are_escaped() {
        assert_eq!(
            css(&page("div", json!({ "title": "A \"b\"" }))),
            "div[title=\"A\\000020\\000022b\\000022\"]"
        );
    }

    #[test]
    fn malformed_trees_are_refused() {
        for json in [
            "",
            "{}",
            r#"{"target":0,"elements":[]}"#,
            r#"{"target":1,"elements":[[1,-1,"html",{}]]}"#,
            r#"{"target":-1,"elements":[[1,-1,"html",{}]]}"#,
            r#"{"target":0,"elements":[[1,0,"html",{}]]}"#,
            r#"{"target":0,"elements":[[1,-2,"html",{}]]}"#,
            r#"{"target":0,"elements":[[1,-1,"html",{"id":1}]]}"#,
        ] {
            assert!(ElementTree::parse(json).is_none(), "{json}");
        }
    }

    #[test]
    fn very_deep_elements_are_refused_instead_of_cut_short() {
        let mut rows = vec![(-1, "html", json!({})), (0, "body", json!({}))];
        rows.extend((1..400).map(|parent| (parent, "div", json!({}))));
        let tree = tree(rows.len() - 1, &rows);
        let selector = tree.selector(tree.target()).unwrap();
        assert!(site_rule("example.com", &selector).is_none());
    }

    #[test]
    fn pages_that_take_too_much_work_are_given_up_on() {
        let mut rows = vec![
            (-1, "html", json!({})),
            (0, "body", json!({})),
            (1, "div", json!({ "id": "promo", "class": "card" })),
        ];
        rows.extend((0..1000).map(|_| (1, "div", json!({ "class": "card" }))));
        let tree = tree(2, &rows);
        assert_eq!(css(&tree), "#promo");
        let selector = tree.selector(2).unwrap();

        // Stops after the element itself was seen, but before the rest of the page was.
        tree.work.set(500);
        assert!(!tree.only_match(&selector, 2));
        assert_eq!(tree.selector(2), None);
    }

    #[test]
    fn an_element_that_takes_too_much_work_to_name_is_found_by_position() {
        let shared = "alpha bravo charlie delta echo foxtrot golf";
        let mut rows = vec![(-1, "html", json!({})), (0, "body", json!({}))];
        rows.extend((0..30_001).map(|_| (1, "div", json!({ "class": shared }))));
        let last = rows.len() - 1;
        rows[last].2 = json!({ "class": format!("{shared} hotel") });
        assert_eq!(
            css(&tree(last, &rows)),
            "body > div.alpha.bravo.charlie.delta.echo.foxtrot.golf.hotel:nth-of-type(30001)"
        );
    }

    #[test]
    fn elements_nested_deeper_than_html_allows_are_refused() {
        let json = |depth: i64| {
            let elements: Vec<_> = (0..depth)
                .map(|it| json!([it, it - 1, "div", {}]))
                .collect();
            json!({ "target": depth - 1, "elements": elements }).to_string()
        };
        assert!(ElementTree::parse(&json(512)).is_some());
        assert!(ElementTree::parse(&json(513)).is_none());
    }

    #[test]
    fn an_element_with_countless_classes_is_named_by_a_few() {
        let classes: Vec<_> = (0..20_000)
            .map(|it| {
                let letter = |it: usize| char::from(b'a' + u8::try_from(it % 26).unwrap());
                format!(
                    "{}{}{}{}",
                    letter(it / 17_576),
                    letter(it / 676),
                    letter(it / 26),
                    letter(it)
                )
            })
            .collect();
        let tree = page("p", json!({ "class": classes.join(" ") }));
        assert!(css(&tree).len() < 100);
    }

    #[test]
    fn rules_only_take_one_plain_host() {
        let selector = page("div", json!({ "id": "promo" })).selector(2).unwrap();
        assert_eq!(
            site_rule("example.com", &selector).as_deref(),
            Some("example.com###promo")
        );
        for host in [
            "",
            "*",
            "example.*",
            "~example.com",
            "a.com,b.com",
            "[::1]",
            "/a/",
            "a.com##body",
            "a.com\nb.com",
        ] {
            assert!(site_rule(host, &selector).is_none(), "{host}");
        }
    }

    #[test]
    fn rules_cover_the_site_and_its_subdomains_only() {
        let selector = page("div", json!({ "id": "promo" })).selector(2).unwrap();
        let rule = site_rule("example.com", &selector).unwrap();
        assert!(hidden_on(&rule, "https://example.com/page"));
        assert!(hidden_on(&rule, "https://www.example.com/"));
        assert!(!hidden_on(&rule, "https://example.org/"));
        assert!(!hidden_on(&rule, "https://notexample.com/"));

        let rule = site_rule("www.example.com", &selector).unwrap();
        assert!(hidden_on(&rule, "https://www.example.com/"));
        assert!(!hidden_on(&rule, "https://example.com/"));
        assert!(!hidden_on(&rule, "https://shop.example.com/"));

        for host in ["localhost", "127.0.0.1"] {
            let rule = site_rule(host, &selector).unwrap();
            assert!(hidden_on(&rule, &format!("http://{host}:8000/")), "{host}");
        }
    }

    #[test]
    fn undo_restores_the_filters_exactly() {
        let rule = "example.com###promo";
        for filters in ["", "! mine", "! mine\n", "a.com##.b\r\n! mine\n\n"] {
            let added = add_rule(filters, rule).unwrap();
            assert!(has_rule(&added, rule));
            assert_eq!(remove_rule(&added, rule), filters);
        }
        assert_eq!(remove_rule("a\nexample.com###promo\nb", rule), "a\nb");
        assert_eq!(remove_rule("a\r\nexample.com###promo", rule), "a");
        assert_eq!(
            remove_rule("example.com###promo2\n", rule),
            "example.com###promo2\n"
        );
        let full = "!".repeat(MAX_CUSTOM_CONTENT_BLOCKER_FILTERS_BYTES - 5);
        assert!(add_rule(&full, rule).is_none());
    }

    #[test]
    fn a_draft_takes_over_what_changed_since_it_was_opened() {
        let cases = [
            // opened, current, draft, merged
            ("", "x\ny\n", "mine", "mine\nx\ny"),
            (
                "a\n",
                "a\nx\ny\n",
                "! note\n\nb\na\n",
                "! note\n\nb\na\nx\ny\n",
            ),
            ("a\nx\ny", "a", "y\r\nmine\r\nx", "mine"),
            ("a\nx", "a\ny", "x\nmine\na\n", "mine\na\ny\n"),
            // Added and removed again in the meantime, and the draft has the same line.
            ("a", "a", "a\nx", "a\nx"),
            // The draft has it already.
            ("a", "a\nx", "x\na", "x\na"),
            // One of two was removed, or both.
            ("x\nx", "x", "x\nmine\nx", "x\nmine"),
            ("x\nx", "", "x\nmine\nx", "mine"),
            // The draft removed one of two as well, or the only one.
            ("a\na", "a", "a", "a"),
            ("a\na", "a", "a\nmine", "a\nmine"),
            ("a\na", "", "a\nmine", "mine"),
            ("a\nb", "b", "b\nmine", "b\nmine"),
            // Only moved, or only blank lines.
            ("a\nb", "b\n\na", "a\nmine\n\nb", "a\nmine\n\nb"),
            // An untouched draft is simply brought up to date.
            ("a\nb", "x\nb\n\na", "a\nb", "x\nb\n\na"),
        ];
        for (opened, current, draft, merged) in cases {
            assert_eq!(
                merge_filters(opened, current, draft),
                merged,
                "{opened:?} {current:?} {draft:?}"
            );
        }
    }
}
