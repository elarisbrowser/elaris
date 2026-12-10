// SPDX-License-Identifier: GPL-3.0-only

//! `chrome.i18n`: an extension's packaged `_locales` catalogs, and what is done with them.
//!
//! Everything here is a pure function of strings, so it can be replaced, or checked against Chromium, without an
//! engine. The behaviour is Chromium 159's, recorded by `tools/extension-compat/i18n_probe.py` and
//! `i18n_load_probe.py` and compared with in this module's tests. Where Chromium's rule was not observed, the item
//! says so.
//!
//! * [`Catalogs::load`] reads and validates every locale of a package (a broken catalog fails the install, whichever
//!   locale it is), and resolves the one the user's language needs: its own locale, its language alone, then
//!   `default_locale`, the first to define a message winning.
//! * [`Catalogs::get_message`] is `chrome.i18n.getMessage`.
//! * [`Catalogs::localise_manifest`] replaces `__MSG_name__` in the manifest's localisable fields.
//!
//! The engine's binding does lookup and nothing else: it is handed [`Catalogs::resolved`], already merged.

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

/// The directory of a package that holds its locales.
pub const LOCALES_DIR: &str = "_locales";
/// The file of one locale.
pub const MESSAGES_FILE: &str = "messages.json";

/// The user's language, as the browser knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiLocale {
    /// A BCP 47 tag, `getUILanguage()`: `en-GB`.
    tag: String,
    /// `getAcceptLanguages()`, most preferred first.
    accept_languages: Vec<String>,
}

impl UiLocale {
    pub fn new(tag: &str, accept_languages: &[&str]) -> Self {
        Self {
            tag: tag.replace('_', "-"),
            accept_languages: accept_languages
                .iter()
                .map(|tag| (*tag).to_owned())
                .collect(),
        }
    }

    /// `chrome.i18n.getUILanguage()`.
    pub fn ui_language(&self) -> &str {
        &self.tag
    }

    /// `chrome.i18n.getAcceptLanguages()`.
    pub fn accept_languages(&self) -> &[String] {
        &self.accept_languages
    }

    /// The locale as a package directory name and `@@ui_locale` spell it: `en_GB`.
    pub fn locale(&self) -> String {
        self.tag.replace('-', "_")
    }
}

impl Default for UiLocale {
    fn default() -> Self {
        Self::new("en-US", &["en-US", "en"])
    }
}

/// The most text one locale's messages may come to once their placeholders are expanded. A catalog reaches the engine
/// whole, so this, the three locales a lookup can merge and JSON escaping stay inside the engine's environment limit.
pub const MAXIMUM_CATALOG_BYTES: usize = 1536 * 1024;

/// Why a package's localisation was refused. Each one fails the install, as in Chromium.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum I18nError {
    #[error("localisation is used, but `default_locale` is not a locale of the package")]
    DefaultLocaleMissing,
    #[error("`default_locale` was specified, but the `_locales` directory is missing")]
    LocalesMissing,
    #[error("the catalog file of locale `{0}` is missing")]
    CatalogMissing(String),
    #[error("the catalog of locale `{locale}` is not valid: {reason}")]
    CatalogInvalid { locale: String, reason: String },
    #[error("variable `{0}` is used but not defined")]
    Undefined(String),
    #[error("a catalog's messages are larger than {MAXIMUM_CATALOG_BYTES} bytes once expanded")]
    TooLarge,
}

/// What the package offers: its directory listing and the files under `_locales`.
pub trait LocaleSource {
    /// The names of the directories directly under `_locales`, or none when there is no such directory.
    fn locale_directories(&self) -> Result<Option<Vec<String>>, I18nError>;
    /// The text of `_locales/<locale>/messages.json`, or `None` when it does not exist.
    fn catalog_text(&self, locale: &str) -> Result<Option<String>, I18nError>;
}

/// The catalogs of one package, validated, and the merge for one language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalogs {
    extension_id: String,
    /// `en_GB`.
    locale: String,
    /// Lowercased message name to its text, placeholders already expanded.
    messages: BTreeMap<String, String>,
}

impl Catalogs {
    /// Validates the package's locales and merges the ones `ui` needs. `Ok(None)` for a package that does not
    /// localise: no `_locales` directory and no `default_locale`.
    pub fn load(
        source: &dyn LocaleSource,
        default_locale: Option<&str>,
        ui: &UiLocale,
    ) -> Result<Option<Self>, I18nError> {
        let directories = source.locale_directories()?;
        let (Some(directories), Some(default_locale)) = (directories.as_ref(), default_locale)
        else {
            return match (directories, default_locale) {
                (None, None) => Ok(None),
                (None, Some(_)) => Err(I18nError::LocalesMissing),
                (Some(_), _) => Err(I18nError::DefaultLocaleMissing),
            };
        };
        let locales: Vec<&String> = directories
            .iter()
            .filter(|name| is_locale_name(name))
            .collect();
        // A directory that is not a locale name is ignored; a `default_locale` that names none is the same as having
        // none.
        if !is_locale_name(default_locale)
            || !locales.iter().any(|name| name.as_str() == default_locale)
        {
            return Err(I18nError::DefaultLocaleMissing);
        }

        let mut chain = parent_locales(&ui.locale());
        if !chain.iter().any(|locale| locale == default_locale) {
            chain.push(default_locale.to_owned());
        }
        // Every catalog is validated, as Chromium does, but only the ones a lookup can fall back through are kept, so
        // many sibling locales cannot add up in memory.
        let mut catalogs = BTreeMap::new();
        for locale in locales {
            let text = source
                .catalog_text(locale)?
                .ok_or_else(|| I18nError::CatalogMissing(locale.clone()))?;
            let parsed = parse_catalog(locale, &text)?;
            if chain.contains(locale) {
                catalogs.insert(locale.clone(), parsed);
            }
        }
        let mut messages = BTreeMap::new();
        for locale in &chain {
            for (name, text) in catalogs.get(locale).into_iter().flatten() {
                messages.entry(name.clone()).or_insert_with(|| text.clone());
            }
        }
        Ok(Some(Self {
            extension_id: String::new(),
            locale: ui.locale(),
            messages,
        }))
    }

    /// Names the extension, which `@@extension_id` answers with. The ID is not known while the manifest is being
    /// localised, so it is added once the extension is identified.
    pub fn with_extension_id(mut self, extension_id: &str) -> Self {
        self.extension_id = extension_id.to_owned();
        self
    }

    /// The messages for the engine's binding: lowercase name to text with placeholders expanded, the predefined
    /// `@@` messages included, so that all the binding does at call time is look a name up and substitute.
    pub fn for_engine(&self) -> BTreeMap<String, String> {
        let mut messages = self.messages.clone();
        for name in PREDEFINED {
            if let Some(value) = self.predefined(name) {
                messages.insert(format!("@@{name}"), value);
            }
        }
        messages
    }

    /// The same for a package that does not localise: only what needs no catalog.
    pub fn for_engine_without_catalogs(
        extension_id: &str,
        ui: &UiLocale,
    ) -> BTreeMap<String, String> {
        Catalogs {
            extension_id: extension_id.to_owned(),
            locale: ui.locale(),
            messages: BTreeMap::new(),
        }
        .for_engine()
    }

    /// `chrome.i18n.getMessage(name, substitutions)`. `None` is `undefined`, which Chromium returns for more than
    /// nine substitutions; a name that is not defined is the empty string.
    pub fn get_message(
        &self,
        name: &str,
        substitutions: &[String],
        escape_lt: bool,
    ) -> Option<String> {
        if substitutions.len() > MAX_SUBSTITUTIONS {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let text = match name.strip_prefix("@@") {
            Some(predefined) => self.predefined(predefined).unwrap_or_default(),
            None => self.messages.get(&name).cloned().unwrap_or_default(),
        };
        let text = replace_placeholders(&text, substitutions);
        Some(if escape_lt {
            text.replace('<', "&lt;")
        } else {
            text
        })
    }

    fn predefined(&self, name: &str) -> Option<String> {
        let language = self.locale.split('_').next().unwrap_or_default();
        let rtl = RTL_LANGUAGES.contains(&language);
        Some(
            match name {
                "extension_id" => self.extension_id.as_str(),
                "ui_locale" => self.locale.as_str(),
                "bidi_dir" => {
                    if rtl {
                        "rtl"
                    } else {
                        "ltr"
                    }
                }
                "bidi_reversed_dir" => {
                    if rtl {
                        "ltr"
                    } else {
                        "rtl"
                    }
                }
                "bidi_start_edge" => {
                    if rtl {
                        "right"
                    } else {
                        "left"
                    }
                }
                "bidi_end_edge" => {
                    if rtl {
                        "left"
                    } else {
                        "right"
                    }
                }
                _ => return None,
            }
            .to_owned(),
        )
    }

    /// Replaces `__MSG_name__` in the manifest's localisable fields: `name`, `short_name`, `description`,
    /// `action.default_title` and each command's `description`. A name that is not defined fails, as in Chromium.
    /// Other fields are left alone (Chromium 159 refused a `version` of `__MSG_x__` as a bad version). Chromium
    /// localises a few more fields (`omnibox.keyword`, theme and file handler strings); those are not observed here.
    pub fn localise_manifest(&self, manifest: &mut Value) -> Result<(), I18nError> {
        let mut fields: Vec<&mut Value> = Vec::new();
        let Some(object) = manifest.as_object_mut() else {
            return Ok(());
        };
        for (key, value) in object.iter_mut() {
            match key.as_str() {
                "name" | "short_name" | "description" => fields.push(value),
                "action" => {
                    if let Some(title) = value.get_mut("default_title") {
                        fields.push(title);
                    }
                }
                "commands" => {
                    for command in value
                        .as_object_mut()
                        .into_iter()
                        .flat_map(|map| map.values_mut())
                    {
                        if let Some(description) = command.get_mut("description") {
                            fields.push(description);
                        }
                    }
                }
                _ => {}
            }
        }
        // The fields together stay inside one catalog's budget, so `__MSG_x__` repeated over a large message cannot
        // make the expansion allocate without bound.
        let mut budget = MAXIMUM_CATALOG_BYTES;
        for field in fields {
            if let Value::String(text) = field {
                *text = self.localise_text(text, &mut budget)?;
            }
        }
        Ok(())
    }

    fn localise_text(&self, text: &str, budget: &mut usize) -> Result<String, I18nError> {
        const OPEN: &str = "__MSG_";
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len()..];
            let Some(end) = after.find("__") else { break };
            let name = &after[..end];
            // `@` is allowed so that a predefined name such as `@@extension_id` is read as a reference and refused:
            // Chromium 159 does not offer predefined messages to the manifest.
            if name.is_empty() || !name.bytes().all(|byte| is_name_byte(byte) || byte == b'@') {
                out.push_str(&rest[..start + OPEN.len()]);
                rest = after;
                continue;
            }
            let message = self
                .messages
                .get(&name.to_ascii_lowercase())
                .ok_or_else(|| I18nError::Undefined(format!("{OPEN}{name}__")))?;
            out.push_str(&rest[..start]);
            out.push_str(message);
            rest = &after[end + 2..];
            if out.len() > *budget {
                return Err(I18nError::TooLarge);
            }
        }
        out.push_str(rest);
        *budget = budget.checked_sub(out.len()).ok_or(I18nError::TooLarge)?;
        Ok(out)
    }
}

/// More substitutions than this make `getMessage` return `undefined`.
pub const MAX_SUBSTITUTIONS: usize = 9;

/// The `@@` messages every extension has.
const PREDEFINED: &[&str] = &[
    "extension_id",
    "ui_locale",
    "bidi_dir",
    "bidi_reversed_dir",
    "bidi_start_edge",
    "bidi_end_edge",
];

/// Languages written right to left, for `@@bidi_dir`.
const RTL_LANGUAGES: &[&str] = &["ar", "fa", "he", "iw", "ps", "sd", "ug", "ur", "yi"];

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// A directory name `_locales` may hold: a language, then `_`-separated parts. A name with a hyphen or a space is not
/// a locale and its directory is ignored (Chromium 159 loaded such packages).
fn is_locale_name(name: &str) -> bool {
    let mut parts = name.split('_');
    let language = parts.next().unwrap_or_default();
    (2..=3).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_lowercase())
        && parts.all(|part| {
            (2..=4).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

/// `en_GB` is looked up as `en_GB`, then `en`.
fn parent_locales(locale: &str) -> Vec<String> {
    let mut chain = vec![locale.to_owned()];
    let mut current = locale;
    while let Some((parent, _)) = current.rsplit_once('_') {
        chain.push(parent.to_owned());
        current = parent;
    }
    chain
}

/// One catalog: lowercase name to text with its placeholders expanded.
fn parse_catalog(locale: &str, text: &str) -> Result<BTreeMap<String, String>, I18nError> {
    let invalid = |reason: String| I18nError::CatalogInvalid {
        locale: locale.to_owned(),
        reason,
    };
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| invalid(error.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("not an object".into()))?;
    let mut messages = BTreeMap::new();
    let mut budget = MAXIMUM_CATALOG_BYTES;
    for (name, entry) in object {
        if name.is_empty() || !name.bytes().all(is_name_byte) {
            return Err(invalid(format!("`{name}` is not a valid message name")));
        }
        let text = entry
            .get("message")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("`{name}` has no `message` string")))?;
        let mut placeholders = BTreeMap::new();
        if let Some(declared) = entry.get("placeholders") {
            let declared = declared
                .as_object()
                .ok_or_else(|| invalid(format!("`{name}` has invalid placeholders")))?;
            for (placeholder, definition) in declared {
                if placeholder.is_empty() || !placeholder.bytes().all(is_name_byte) {
                    return Err(invalid(format!(
                        "`{placeholder}` is not a valid placeholder name"
                    )));
                }
                let content = definition
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        invalid(format!("placeholder `{placeholder}` has no `content`"))
                    })?;
                placeholders
                    .entry(placeholder.to_ascii_lowercase())
                    .or_insert_with(|| content.to_owned());
            }
        }
        let expanded = expand_variables(text, &placeholders, &mut budget)?;
        // Keys are visited in sorted order, so of two that differ only by case the later one wins, as in Chromium.
        messages.insert(name.to_ascii_lowercase(), expanded);
    }
    Ok(messages)
}

/// Replaces `$name$` with the message's placeholder of that name. A `$`-delimited run that is not a name (`$$`, a
/// price, a space) is left as it is; a name that no placeholder defines is an error.
fn expand_variables(
    text: &str,
    placeholders: &BTreeMap<String, String>,
    budget: &mut usize,
) -> Result<String, I18nError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(begin) = rest.find('$') {
        let Some(length) = rest[begin + 1..].find('$') else {
            break;
        };
        let name = &rest[begin + 1..begin + 1 + length];
        if name.is_empty() || !name.bytes().all(is_name_byte) {
            // The closing `$` may open the next run.
            out.push_str(&rest[..begin + 1 + length]);
            rest = &rest[begin + 1 + length..];
            continue;
        }
        let value = placeholders
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| I18nError::Undefined(format!("${name}$")))?;
        out.push_str(&rest[..begin]);
        out.push_str(value);
        rest = &rest[begin + length + 2..];
        // Checked as it grows, so a hostile catalog cannot make the expansion allocate without bound.
        if out.len() > *budget {
            return Err(I18nError::TooLarge);
        }
    }
    out.push_str(rest);
    *budget = budget.checked_sub(out.len()).ok_or(I18nError::TooLarge)?;
    Ok(out)
}

/// Chromium's `ReplaceStringPlaceholders`: `$1` to `$9` (and more digits) take a substitution, a run of `$`s after a
/// `$` is kept, a `$` that ends the text is dropped, and so is one followed by anything else.
fn replace_placeholders(text: &str, substitutions: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        match chars.get(i) {
            None => {}
            Some('$') => {
                while chars.get(i) == Some(&'$') {
                    out.push('$');
                    i += 1;
                }
            }
            Some(digit) if digit.is_ascii_digit() => {
                let mut index = 0usize;
                while let Some(digit) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    index = index.saturating_mul(10).saturating_add(digit as usize);
                    i += 1;
                }
                if let Some(substitution) = index
                    .checked_sub(1)
                    .and_then(|index| substitutions.get(index))
                {
                    out.push_str(substitution);
                }
            }
            // `$` and then an ordinary character: the `$` goes, the character stays.
            Some(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn expansion_is_linear_and_bounded() {
        let placeholders = BTreeMap::from([("x".to_owned(), "a".repeat(1024 * 1024))]);
        let mut budget = MAXIMUM_CATALOG_BYTES;
        // 65,536 references to a 1 MiB value would be 64 GiB; it is refused as soon as the budget is crossed.
        assert_eq!(
            expand_variables(&"$x$".repeat(65_536), &placeholders, &mut budget),
            Err(I18nError::TooLarge)
        );
        let small = BTreeMap::from([("x".to_owned(), "a".to_owned())]);
        let mut budget = MAXIMUM_CATALOG_BYTES;
        let text = "$x$".repeat(400_000);
        assert_eq!(
            expand_variables(&text, &small, &mut budget).unwrap().len(),
            400_000
        );
    }

    /// A package in memory: locale directory to its catalog text, `None` for a directory with no catalog file.
    #[derive(Default)]
    struct Memory {
        has_locales: bool,
        catalogs: BTreeMap<String, Option<String>>,
    }

    impl Memory {
        fn with(mut self, locale: &str, text: &str) -> Self {
            self.has_locales = true;
            self.catalogs
                .insert(locale.to_owned(), Some(text.to_owned()));
            self
        }
    }

    impl LocaleSource for Memory {
        fn locale_directories(&self) -> Result<Option<Vec<String>>, I18nError> {
            Ok(self
                .has_locales
                .then(|| self.catalogs.keys().cloned().collect()))
        }
        fn catalog_text(&self, locale: &str) -> Result<Option<String>, I18nError> {
            Ok(self.catalogs.get(locale).cloned().flatten())
        }
    }

    const EN: &str = r#"{"hello":{"message":"Hello"},"extName":{"message":"Probe"}}"#;

    fn load(
        source: &Memory,
        default: Option<&str>,
        ui: &UiLocale,
    ) -> Result<Option<Catalogs>, I18nError> {
        Catalogs::load(source, default, ui).map(|found| {
            found.map(|catalogs| catalogs.with_extension_id("abcdefghijklmnopabcdefghijklmnop"))
        })
    }

    fn en_gb() -> UiLocale {
        UiLocale::new("en-GB", &["en-GB", "en-US", "en"])
    }

    #[test]
    fn locales_fall_back_from_the_region_to_the_language_to_the_default() {
        let source = Memory::default()
            .with(
                "en",
                r#"{"a":{"message":"en a"},"b":{"message":"en b"},"c":{"message":"en c"}}"#,
            )
            .with(
                "en_GB",
                r#"{"a":{"message":"gb a"},"b":{"message":"gb b"}}"#,
            )
            .with(
                "fr",
                r#"{"a":{"message":"fr a"},"c":{"message":"fr c"},"d":{"message":"fr d"}}"#,
            )
            .with("pt", r#"{"p":{"message":"pt p"}}"#)
            .with("pt_BR", r#"{"q":{"message":"br q"}}"#);
        let gb = load(&source, Some("en"), &en_gb()).unwrap().unwrap();
        assert_eq!(gb.get_message("a", &[], false).unwrap(), "gb a");
        assert_eq!(gb.get_message("c", &[], false).unwrap(), "en c");
        // `fr` is not in the chain of `en_GB`, even though the message exists there.
        assert_eq!(gb.get_message("d", &[], false).unwrap(), "");

        // Not observed in the Chromium probe (this machine's UI language cannot be changed on macOS), but its rule
        // is the same chain: `pt_BR`, `pt`, then the default.
        let br = load(&source, Some("en"), &UiLocale::new("pt-BR", &["pt-BR"]))
            .unwrap()
            .unwrap();
        assert_eq!(br.get_message("q", &[], false).unwrap(), "br q");
        assert_eq!(br.get_message("p", &[], false).unwrap(), "pt p");
        assert_eq!(br.get_message("a", &[], false).unwrap(), "en a");
        let none = load(&source, Some("en"), &UiLocale::new("de", &["de"]))
            .unwrap()
            .unwrap();
        assert_eq!(none.get_message("a", &[], false).unwrap(), "en a");
    }

    #[test]
    fn a_package_without_locales_or_a_default_is_not_localised_and_other_combinations_fail() {
        assert_eq!(load(&Memory::default(), None, &en_gb()), Ok(None));
        assert_eq!(
            load(&Memory::default(), Some("en"), &en_gb()),
            Err(I18nError::LocalesMissing)
        );
        let source = Memory::default().with("en", EN);
        assert_eq!(
            load(&source, None, &en_gb()),
            Err(I18nError::DefaultLocaleMissing)
        );
        for default in ["de", "en-US", "not a locale", "EN", ""] {
            assert_eq!(
                load(&source, Some(default), &en_gb()),
                Err(I18nError::DefaultLocaleMissing),
                "{default:?}"
            );
        }
    }

    #[test]
    fn every_locale_is_validated_not_only_the_one_in_use() {
        let broken = Memory::default().with("en", EN).with("fr", "{ not json");
        assert!(matches!(
            load(&broken, Some("en"), &en_gb()),
            Err(I18nError::CatalogInvalid { .. })
        ));
        let mut missing = Memory::default().with("en", EN);
        missing.catalogs.insert("fr".into(), None);
        assert_eq!(
            load(&missing, Some("en"), &en_gb()),
            Err(I18nError::CatalogMissing("fr".into()))
        );
        // A directory that is not a locale name is ignored, so it cannot break anything.
        let mut ignored = Memory::default().with("en", EN).with("en-US", "{ not json");
        ignored.catalogs.insert("not a locale".into(), None);
        assert!(load(&ignored, Some("en"), &en_gb()).unwrap().is_some());
    }

    #[test]
    fn malformed_catalogs_are_refused() {
        for (text, why) in [
            ("[]", "not an object"),
            ("{ not json", "not json"),
            (r#"{"bad":{}}"#, "no message"),
            (r#"{"bad":{"message":5}}"#, "message is not a string"),
            (r#"{"a b":{"message":"x"}}"#, "key with a space"),
            (r#"{"é":{"message":"x"}}"#, "non-ASCII key"),
            (
                r#"{"bad":{"message":"$x$","placeholders":{"x":{}}}}"#,
                "placeholder without content",
            ),
            (
                r#"{"bad":{"message":"x","placeholders":{"a b":{"content":"1"}}}}"#,
                "placeholder name",
            ),
            (r#"{"bad":{"message":"[$nothere$]"}}"#, "undefined variable"),
            (r#"{"bad":{"message":"$1$2"}}"#, "$1$ is a variable"),
        ] {
            let source = Memory::default().with("en", text);
            assert!(load(&source, Some("en"), &en_gb()).is_err(), "{why}");
        }
        for text in [
            "{}",
            r#"{"ok":{"message":"5$ and $x and $$ and $ "}}"#,
            r#"{"Hello":{"message":"y"},"hello":{"message":"z"}}"#,
            r#"{"x":{"message":"$a$","placeholders":{"a":{"content":"1"},"A":{"content":"2"}}}}"#,
            r#"{"extra":{"message":"m","unknownField":1}}"#,
        ] {
            let source = Memory::default().with("en", text);
            assert!(load(&source, Some("en"), &en_gb()).is_ok(), "{text}");
        }
    }

    #[test]
    fn of_two_names_that_differ_only_by_case_the_one_sorting_last_wins() {
        // The Chromium probe has `hello` and `Hello`; `getMessage("hello")` answered with the text of `hello`, which
        // sorts after `Hello`.
        let source = Memory::default().with(
            "en",
            r#"{"hello":{"message":"lower"},"Hello":{"message":"upper"}}"#,
        );
        let catalogs = load(&source, Some("en"), &en_gb()).unwrap().unwrap();
        assert_eq!(catalogs.get_message("HELLO", &[], false).unwrap(), "lower");
    }

    #[test]
    fn manifest_fields_are_localised_and_undefined_names_fail() {
        let source = Memory::default().with("en", EN);
        let catalogs = load(&source, Some("en"), &en_gb()).unwrap().unwrap();
        let mut manifest: Value = serde_json::json!({
            "name": "__MSG_EXTNAME__",
            "short_name": "a __MSG_hello__ b",
            "description": "plain",
            "version": "__MSG_hello__",
            "action": { "default_title": "__MSG_hello__" },
            "commands": { "go": { "description": "__MSG_hello__" } },
            "other": "__MSG_hello__",
        });
        catalogs.localise_manifest(&mut manifest).unwrap();
        assert_eq!(manifest["name"], "Probe");
        assert_eq!(manifest["short_name"], "a Hello b");
        assert_eq!(manifest["action"]["default_title"], "Hello");
        assert_eq!(manifest["commands"]["go"]["description"], "Hello");
        // Left alone, so the version is still refused as Chromium refused it.
        assert_eq!(manifest["version"], "__MSG_hello__");
        assert_eq!(manifest["other"], "__MSG_hello__");
        for undefined in ["__MSG_nope__", "__MSG_@@extension_id__"] {
            let mut manifest = serde_json::json!({ "name": undefined });
            assert!(
                catalogs.localise_manifest(&mut manifest).is_err(),
                "{undefined}"
            );
        }
        // Text that only looks like a reference is left as it is.
        let mut manifest = serde_json::json!({ "name": "__MSG_ and __MSG___ and __MSG_x" });
        catalogs.localise_manifest(&mut manifest).unwrap();
        assert_eq!(manifest["name"], "__MSG_ and __MSG___ and __MSG_x");
    }

    #[test]
    fn right_to_left_languages_flip_the_bidi_messages() {
        let source = Memory::default().with("en", EN);
        let ar = load(&source, Some("en"), &UiLocale::new("ar", &["ar"]))
            .unwrap()
            .unwrap();
        let get = |name: &str| ar.get_message(name, &[], false).unwrap();
        assert_eq!(
            (
                get("@@bidi_dir").as_str(),
                get("@@bidi_start_edge").as_str()
            ),
            ("rtl", "right")
        );
        assert_eq!(
            (
                get("@@bidi_reversed_dir").as_str(),
                get("@@bidi_end_edge").as_str()
            ),
            ("ltr", "left")
        );
    }

    #[test]
    fn escape_lt_escapes_after_substitution() {
        let source = Memory::default().with("en", r#"{"m":{"message":"a<b $1"}}"#);
        let catalogs = load(&source, Some("en"), &en_gb()).unwrap().unwrap();
        assert_eq!(
            catalogs.get_message("m", &["<x>".into()], true).unwrap(),
            "a&lt;b &lt;x>"
        );
        assert_eq!(
            catalogs.get_message("m", &["<x>".into()], false).unwrap(),
            "a<b <x>"
        );
    }

    // ---- Parity with the recorded Chromium 159 results -----------------------------------------------------------

    struct Directory(PathBuf);

    impl LocaleSource for Directory {
        fn locale_directories(&self) -> Result<Option<Vec<String>>, I18nError> {
            let Ok(entries) = std::fs::read_dir(self.0.join(LOCALES_DIR)) else {
                return Ok(None);
            };
            Ok(Some(
                entries
                    .flatten()
                    .filter(|entry| entry.path().is_dir())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect(),
            ))
        }
        fn catalog_text(&self, locale: &str) -> Result<Option<String>, I18nError> {
            Ok(
                std::fs::read_to_string(self.0.join(LOCALES_DIR).join(locale).join(MESSAGES_FILE))
                    .ok(),
            )
        }
    }

    fn probe_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/extension-compat/i18n-probe")
    }

    #[test]
    fn getmessage_matches_what_chromium_returned() {
        let baseline: Value = serde_json::from_str(
            &std::fs::read_to_string(probe_dir().join("chromium-159-en-GB.json")).unwrap(),
        )
        .unwrap();
        let want = &baseline["en-GB"];
        let catalogs = Catalogs::load(&Directory(probe_dir()), Some("en"), &en_gb())
            .unwrap()
            .unwrap()
            .with_extension_id("<id>");
        let strings = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>()
        };
        // The substitutions the probe passed. A number, `null`, `undefined` and an object are ignored by Chromium and
        // so arrive here as none; an array's items are converted to strings.
        let cases: Vec<(&str, &str, Vec<String>)> = vec![
            ("sub:greeting:array", "greeting", strings(&["Ann", "3"])),
            ("sub:greeting:none", "greeting", vec![]),
            ("sub:greeting:one", "greeting", strings(&["Ann"])),
            ("sub:greeting:string", "greeting", strings(&["Ann"])),
            ("sub:greeting:number", "greeting", vec![]),
            ("sub:greeting:null", "greeting", vec![]),
            ("sub:greeting:undefined", "greeting", vec![]),
            ("sub:greeting:obj", "greeting", vec![]),
            (
                "sub:greeting:arrObj",
                "greeting",
                strings(&["[object Object]", "null"]),
            ),
            ("sub:direct:two", "direct", strings(&["A", "B"])),
            ("sub:direct:one", "direct", strings(&["A"])),
            ("sub:dollars", "dollars", strings(&["X"])),
            (
                "sub:nine",
                "nine",
                strings(&["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
            ),
            (
                "sub:nine:ten",
                "nine",
                strings(&["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"]),
            ),
            (
                "sub:ten",
                "ten",
                strings(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]),
            ),
            ("sub:hello:extra", "hello", strings(&["unused"])),
            ("sub:id", "id", strings(&["a$1b"])),
        ];
        let mut checked = 0;
        for (key, name, subs) in cases {
            let got = match catalogs.get_message(name, &subs, false) {
                Some(value) => serde_json::json!({ "value": value }),
                None => serde_json::json!({ "undefined": true }),
            };
            assert_eq!(got, want[key], "{key}");
            checked += 1;
        }
        for (key, expected) in want.as_object().unwrap() {
            if let Some(name) = key.strip_prefix("get:") {
                let got = catalogs.get_message(name, &[], false).unwrap();
                assert_eq!(&serde_json::json!({ "value": got }), expected, "{key}");
                checked += 1;
            }
        }
        assert!(checked > 40, "only {checked} cases were compared");
        // The extension ID in the baseline is a placeholder, so the one case that depends on it is checked by shape.
        assert_eq!(want["uiLanguage"], en_gb().ui_language());
        assert_eq!(
            want["acceptLanguages:promise"],
            serde_json::json!(en_gb().accept_languages())
        );
    }

    #[test]
    fn the_manifest_of_the_probe_is_localised_as_chromium_localised_it() {
        let baseline: Value = serde_json::from_str(
            &std::fs::read_to_string(probe_dir().join("chromium-159-en-GB.json")).unwrap(),
        )
        .unwrap();
        let catalogs = Catalogs::load(&Directory(probe_dir()), Some("en"), &en_gb())
            .unwrap()
            .unwrap()
            .with_extension_id("<id>");
        let mut manifest: Value = serde_json::from_str(
            &std::fs::read_to_string(probe_dir().join("manifest.json")).unwrap(),
        )
        .unwrap();
        catalogs.localise_manifest(&mut manifest).unwrap();
        let want = &baseline["en-GB"]["manifest"];
        assert_eq!(manifest["name"], want["name"]);
        assert_eq!(manifest["description"], want["description"]);
    }
}
