// SPDX-License-Identifier: GPL-3.0-only

#![cfg_attr(not(feature = "ladybird-bridge"), allow(dead_code))]

//! Browser-owned `chrome.action` state, kept separate from renderer contexts.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use elaris_webext_manifest::ResourcePath;
use serde_json::{Value, json};

use super::state::{self, ExtensionEntry};

const MAX_ICON_DATA_SIDE: u64 = 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ActionDetails {
    pub(crate) title: Option<String>,
    pub(crate) popup: Option<Option<String>>,
    pub(crate) badge_text: Option<String>,
    pub(crate) badge_background_color: Option<Value>,
    pub(crate) badge_text_color: Option<Value>,
    pub(crate) icon: Option<String>,
    pub(crate) icon_data: Option<Arc<[u8]>>,
    pub(crate) enabled: Option<bool>,
}

#[derive(Clone, Debug, Default)]
struct ExtensionAction {
    default_title: String,
    default_popup: Option<String>,
    default_icon: Option<String>,
    default_icon_data: Option<Arc<[u8]>>,
    global: ActionDetails,
    tabs: BTreeMap<u64, ActionDetails>,
}

#[derive(Default)]
struct Store {
    extensions: BTreeMap<String, ExtensionAction>,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    extensions: BTreeMap::new(),
});

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn reset(entries: &[ExtensionEntry]) {
    let ids: std::collections::BTreeSet<_> =
        entries.iter().map(|entry| entry.id.as_str()).collect();
    let mut store = store();
    store.extensions.retain(|id, _| ids.contains(id.as_str()));
    for extension in entries {
        let action = store.extensions.entry(extension.id.clone()).or_default();
        action.default_title = extension
            .action_title
            .clone()
            .unwrap_or_else(|| extension.name.clone());
        action.default_popup = extension.popup.clone();
        action.default_icon = extension.icon.clone();
        action.default_icon_data = extension.icon_data.clone();
    }
}

/// Drops per-tab overrides when the browser closes a tab.
pub(crate) fn remove_tab(tab: u64) {
    for action in store().extensions.values_mut() {
        action.tabs.remove(&tab);
    }
}

/// Replaces an icon's decoded source after the trusted extension package reader verified it.
pub(crate) fn set_icon_data(extension: &str, tab: Option<u64>, data: Arc<[u8]>) {
    if let Some(action) = store().extensions.get_mut(extension) {
        let target = match tab {
            Some(tab) => action.tabs.entry(tab).or_default(),
            None => &mut action.global,
        };
        target.icon_data = Some(data);
    }
}

/// The resource requested by a `setIcon({path})` call, for loading through the package boundary.
pub(crate) fn icon_resource(request: &str) -> Option<(ResourcePath, Option<u64>)> {
    let request = serde_json::from_str::<Value>(request).ok()?;
    if request.get("api")?.as_str()? != "action" || request.get("method")?.as_str()? != "setIcon" {
        return None;
    }
    let args = request.get("args")?.as_array()?;
    let details = args.first()?.as_object()?;
    let path = select_icon_path(details.get("path")?)?;
    let path = ResourcePath::parse(path).ok()?;
    let tab = match details.get("tabId") {
        None => None,
        Some(value) => Some(value.as_u64()?),
    };
    Some((path, tab))
}

pub(crate) fn details(extension: &str, tab: Option<u64>) -> Option<ActionDetails> {
    let store = store();
    let action = store.extensions.get(extension)?;
    let tab_details = tab.and_then(|id| action.tabs.get(&id));
    Some(ActionDetails {
        title: tab_details
            .and_then(|details| details.title.clone())
            .or_else(|| action.global.title.clone())
            .or_else(|| Some(action.default_title.clone())),
        popup: tab_details
            .and_then(|details| details.popup.clone())
            .or_else(|| action.global.popup.clone())
            .or_else(|| Some(action.default_popup.clone())),
        badge_text: tab_details
            .and_then(|details| details.badge_text.clone())
            .or_else(|| action.global.badge_text.clone())
            .or_else(|| Some(String::new())),
        badge_background_color: tab_details
            .and_then(|details| details.badge_background_color.clone())
            .or_else(|| action.global.badge_background_color.clone()),
        badge_text_color: tab_details
            .and_then(|details| details.badge_text_color.clone())
            .or_else(|| action.global.badge_text_color.clone()),
        icon: tab_details
            .and_then(|details| details.icon.clone())
            .or_else(|| action.global.icon.clone())
            .or_else(|| action.default_icon.clone()),
        icon_data: tab_details
            .and_then(|details| details.icon_data.clone())
            .or_else(|| action.global.icon_data.clone())
            .or_else(|| action.default_icon_data.clone()),
        enabled: tab_details
            .and_then(|details| details.enabled)
            .or(action.global.enabled)
            .or(Some(true)),
    })
}

pub(crate) fn is_enabled(extension: &str, tab: Option<u64>) -> bool {
    details(extension, tab).is_some_and(|details| details.enabled.unwrap_or(true))
}

/// Handles an action host call after the browser process has authenticated the extension context.
pub(crate) fn handle(extension: &str, request: &str) -> String {
    let parsed = serde_json::from_str::<Value>(request);
    let updates_ui = parsed.as_ref().ok().is_some_and(|request| {
        request
            .get("method")
            .and_then(Value::as_str)
            .is_some_and(|method| !method.starts_with("get") && method != "isEnabled")
    });
    let result = parsed
        .map_err(|_| "Invalid arguments.".to_owned())
        .and_then(|request| handle_value(extension, &request));
    if result.is_ok() && updates_ui {
        crate::engine::wake_all_windows();
    }
    match result {
        Ok(value) => json!({ "ok": value }).to_string(),
        Err(error) => json!({ "error": error }).to_string(),
    }
}

fn handle_value(extension: &str, request: &Value) -> Result<Value, String> {
    if request.get("api").and_then(Value::as_str) != Some("action")
        || request.get("op").and_then(Value::as_str) != Some("host")
    {
        return Err("Invalid arguments.".into());
    }
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .ok_or("Invalid arguments.")?;
    let args = request
        .get("args")
        .and_then(Value::as_array)
        .ok_or("Invalid arguments.")?;
    let reads = matches!(
        method,
        "isEnabled"
            | "getTitle"
            | "getPopup"
            | "getBadgeText"
            | "getBadgeBackgroundColor"
            | "getBadgeTextColor"
    );
    if (reads && args.len() > 1)
        || (!reads && !matches!(method, "enable" | "disable" | "openPopup") && args.len() != 1)
        || (matches!(method, "enable" | "disable") && args.len() > 1)
        || (method == "openPopup" && !args.is_empty())
    {
        return Err("Invalid arguments.".into());
    }
    let mut store = store();
    let action = store
        .extensions
        .get_mut(extension)
        .ok_or("Extension context invalidated.")?;
    if method == "openPopup" {
        if request.get("trusted").and_then(Value::as_bool) != Some(true) {
            return Err("This context cannot open an extension action popup.".into());
        }
        let context = request
            .get("contextId")
            .and_then(Value::as_u64)
            .filter(|context| *context != 0)
            .ok_or("The extension context is unavailable.")?;
        let request_id = request
            .get("requestId")
            .and_then(Value::as_u64)
            .filter(|request| *request != 0)
            .ok_or("The extension request is unavailable.")?;
        state::queue_action_popup(extension, context, request_id)?;
        return Ok(json!({ "pending": true }));
    }
    if method == "isEnabled" || method.starts_with("get") {
        let tab = tab_id(args.first())?;
        if let Some(tab) = tab
            && !state::extension_can_access_tab(extension, tab)
        {
            return Err(format!("No tab with id: {tab}"));
        }
        let details = tab
            .and_then(|id| action.tabs.get(&id))
            .cloned()
            .unwrap_or_default();
        let global = &action.global;
        let value = match method {
            "getTitle" => Value::String(
                details
                    .title
                    .or_else(|| global.title.clone())
                    .unwrap_or_else(|| action.default_title.clone()),
            ),
            "getPopup" => Value::String(popup_path(
                extension,
                details
                    .popup
                    .or_else(|| global.popup.clone())
                    .unwrap_or_else(|| action.default_popup.clone()),
            )),
            "getBadgeText" => Value::String(
                details
                    .badge_text
                    .or_else(|| global.badge_text.clone())
                    .unwrap_or_default(),
            ),
            "getBadgeBackgroundColor" => details
                .badge_background_color
                .or_else(|| global.badge_background_color.clone())
                .unwrap_or(json!([217, 48, 37, 255])),
            "getBadgeTextColor" => details
                .badge_text_color
                .or_else(|| global.badge_text_color.clone())
                .unwrap_or(json!([255, 255, 255, 255])),
            "isEnabled" => Value::Bool(details.enabled.or(global.enabled).unwrap_or(true)),
            _ => return Err("Invalid arguments.".into()),
        };
        return Ok(value);
    }
    if method == "setBadgeText"
        && args
            .first()
            .and_then(Value::as_object)
            .and_then(|details| details.get("text"))
            .is_some_and(Value::is_null)
    {
        let tab = tab_id(args.first())?;
        if let Some(tab) = tab {
            if !state::extension_can_access_tab(extension, tab) {
                return Err(format!("No tab with id: {tab}"));
            }
            action.tabs.entry(tab).or_default().badge_text = None;
        } else {
            action.global.badge_text = Some(String::new());
        }
        return Ok(Value::Null);
    }
    let (properties, tab) = parse_set(method, args, extension)?;
    if let Some(tab) = tab
        && !state::extension_can_access_tab(extension, tab)
    {
        return Err(format!("No tab with id: {tab}"));
    }
    let target = match tab {
        Some(tab) => action.tabs.entry(tab).or_default(),
        None => &mut action.global,
    };
    if let Some(value) = properties.title {
        target.title = Some(value);
    }
    if let Some(value) = properties.popup {
        target.popup = Some(value);
    }
    if let Some(value) = properties.badge_text {
        target.badge_text = Some(value);
    }
    if let Some(value) = properties.badge_background_color {
        target.badge_background_color = Some(value);
    }
    if let Some(value) = properties.badge_text_color {
        target.badge_text_color = Some(value);
    }
    if let Some(value) = properties.icon {
        target.icon = Some(value);
    }
    if let Some(value) = properties.icon_data {
        target.icon_data = Some(value);
    }
    if let Some(value) = properties.enabled {
        target.enabled = Some(value);
    }
    Ok(Value::Null)
}

fn tab_id(value: Option<&Value>) -> Result<Option<u64>, String> {
    let Some(value) = value else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    if let Some(tab) = value.as_u64() {
        return Ok(Some(tab));
    }
    let object = value.as_object().ok_or("Invalid arguments.")?;
    match object.get("tabId") {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| "Invalid arguments.".into()),
    }
}

fn parse_set(
    method: &str,
    args: &[Value],
    extension: &str,
) -> Result<(ActionDetails, Option<u64>), String> {
    let properties = args.first().and_then(Value::as_object);
    let tab = if matches!(method, "enable" | "disable") {
        args.first()
            .map(|value| value.as_u64().ok_or("Invalid arguments."))
            .transpose()?
    } else {
        match properties.and_then(|properties| properties.get("tabId")) {
            None => None,
            Some(value) => Some(value.as_u64().ok_or("Invalid arguments.")?),
        }
    };
    if !matches!(method, "enable" | "disable") && properties.is_none() {
        return Err("Invalid arguments.".into());
    }
    let mut details = ActionDetails::default();
    let property = match method {
        "setTitle" => "title",
        "setPopup" => "popup",
        "setBadgeText" => "text",
        "setBadgeBackgroundColor" | "setBadgeTextColor" => "color",
        "setIcon" => "path",
        _ => "",
    };
    let value = properties.and_then(|properties| properties.get(property));
    match method {
        "setTitle" => {
            details.title = Some(
                value
                    .and_then(Value::as_str)
                    .ok_or("Invalid arguments.")?
                    .into(),
            )
        }
        "setPopup" => {
            let popup = value.and_then(Value::as_str).ok_or("Invalid arguments.")?;
            let popup = if popup.is_empty() {
                None
            } else {
                let path = ResourcePath::parse(popup).map_err(|_| "Invalid popup path.")?;
                Some(format!("chrome-extension://{extension}/{path}"))
            };
            details.popup = Some(popup);
        }
        "setBadgeText" => {
            details.badge_text = Some(
                value
                    .and_then(Value::as_str)
                    .ok_or("Invalid arguments.")?
                    .into(),
            );
        }
        "setBadgeBackgroundColor" => {
            details.badge_background_color = Some(parse_color(value.ok_or("Invalid arguments.")?)?);
        }
        "setBadgeTextColor" => {
            let color = parse_color(value.ok_or("Invalid arguments.")?)?;
            if color[3].as_u64() == Some(0) {
                return Err("Badge text color must not be transparent.".into());
            }
            details.badge_text_color = Some(color);
        }
        "setIcon" => {
            let image_data = properties
                .and_then(|properties| properties.get("imageData"))
                .filter(|value| !value.is_null());
            if let Some(image_data) = image_data {
                details.icon_data = Some(encode_image_data(image_data)?);
            } else {
                let path = properties
                    .and_then(|properties| properties.get("path"))
                    .and_then(select_icon_path)
                    .ok_or("Invalid arguments.")?;
                let path = ResourcePath::parse(path).map_err(|_| "Invalid icon path.")?;
                details.icon = Some(path.to_string());
            }
        }
        "enable" => details.enabled = Some(true),
        "disable" => details.enabled = Some(false),
        _ => return Err("Invalid arguments.".into()),
    }
    Ok((details, tab))
}

fn popup_path(extension: &str, popup: Option<String>) -> String {
    let Some(popup) = popup else {
        return String::new();
    };
    popup
        .strip_prefix(&format!("chrome-extension://{extension}/"))
        .unwrap_or(&popup)
        .to_owned()
}

fn select_icon_path(value: &Value) -> Option<&str> {
    if let Some(path) = value.as_str() {
        return Some(path);
    }
    let icons = value.as_object()?;
    let candidates = icons
        .iter()
        .filter_map(|(size, path)| Some((size.parse::<u32>().ok()?, path.as_str()?)))
        .collect::<Vec<_>>();
    candidates
        .iter()
        .filter(|(size, _)| *size >= 32)
        .min_by_key(|(size, _)| *size)
        .or_else(|| candidates.iter().max_by_key(|(size, _)| *size))
        .map(|(_, path)| *path)
}

fn select_image_data(value: &Value) -> Option<&Value> {
    if value.get("width").is_some() && value.get("height").is_some() && value.get("data").is_some()
    {
        return Some(value);
    }
    let icons = value.as_object()?;
    let candidates = icons
        .iter()
        .filter_map(|(size, data)| Some((size.parse::<u32>().ok()?, data)))
        .collect::<Vec<_>>();
    candidates
        .iter()
        .filter(|(size, _)| *size >= 32)
        .min_by_key(|(size, _)| *size)
        .or_else(|| candidates.iter().max_by_key(|(size, _)| *size))
        .map(|(_, data)| *data)
}

/// Converts the structured-cloned `ImageData` payload from the JS host call into a bounded PNG.
/// JSON serialisation may represent a typed array as an indexed object, so both that shape and an
/// ordinary JSON array are accepted.
fn encode_image_data(value: &Value) -> Result<Arc<[u8]>, String> {
    let image = select_image_data(value).ok_or("Invalid imageData.")?;
    let width = image
        .get("width")
        .and_then(Value::as_u64)
        .filter(|width| (1..=MAX_ICON_DATA_SIDE).contains(width))
        .ok_or("Invalid imageData dimensions.")?;
    let height = image
        .get("height")
        .and_then(Value::as_u64)
        .filter(|height| (1..=MAX_ICON_DATA_SIDE).contains(height))
        .ok_or("Invalid imageData dimensions.")?;
    let byte_count = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or("Invalid imageData dimensions.")?;
    let data = image.get("data").ok_or("Invalid imageData.")?;
    let mut rgba = Vec::with_capacity(byte_count);
    match data {
        Value::Array(values) if values.len() == byte_count => {
            for value in values {
                rgba.push(
                    value
                        .as_u64()
                        .filter(|channel| *channel <= 255)
                        .ok_or("Invalid imageData pixels.")? as u8,
                );
            }
        }
        Value::Object(values) if values.len() == byte_count => {
            for index in 0..byte_count {
                rgba.push(
                    values
                        .get(&index.to_string())
                        .and_then(Value::as_u64)
                        .filter(|channel| *channel <= 255)
                        .ok_or("Invalid imageData pixels.")? as u8,
                );
            }
        }
        _ => return Err("Invalid imageData pixels.".into()),
    }

    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| "Could not encode imageData.")?;
        writer
            .write_image_data(&rgba)
            .map_err(|_| "Could not encode imageData.")?;
    }
    Ok(Arc::from(png))
}

fn parse_color(value: &Value) -> Result<Value, String> {
    if let Some(color) = value.as_str() {
        let rgba = parse_css_color(color).ok_or("Invalid color.")?;
        return Ok(Value::Array(rgba.into_iter().map(Value::from).collect()));
    }
    let components = value.as_array().ok_or("Invalid color.")?;
    if components.len() != 4
        || components
            .iter()
            .any(|component| component.as_u64().is_none_or(|component| component > 255))
    {
        return Err("Invalid color.".into());
    }
    Ok(Value::Array(components.clone()))
}

/// Converts the normalized RGBA value returned by the action host into Elaris UI's linear color.
pub(crate) fn ui_color(value: Option<&Value>) -> Option<elaris_ui::Color> {
    let [r, g, b, a] = value?.as_array()?.as_slice() else {
        return None;
    };
    let channel = |value: &Value| {
        value
            .as_u64()
            .filter(|value| *value <= 255)
            .map(|value| value as f32 / 255.0)
    };
    let [r, g, b, a] = [channel(r)?, channel(g)?, channel(b)?, channel(a)?];
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(elaris_ui::Color {
        r: linear(r),
        g: linear(g),
        b: linear(b),
        a,
    })
}

pub(crate) fn default_badge_background() -> elaris_ui::Color {
    let linear = |channel: u8| {
        let channel = f32::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    elaris_ui::Color {
        r: linear(217),
        g: linear(48),
        b: linear(37),
        a: 1.0,
    }
}

fn parse_css_color(input: &str) -> Option<[u64; 4]> {
    csscolorparser::parse(input)
        .ok()
        .map(|color| color.to_rgba8().map(u64::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_store() {
        let _ = state::retire(998);
        let entries = [ExtensionEntry {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            generation: 1,
            name: "Example".into(),
            action_title: Some("Action".into()),
            popup: Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/popup.html".into()),
            options: None,
            private_allowed: false,
            icon: Some("icon.png".into()),
            icon_data: None,
        }];
        state::set_extensions(entries.to_vec());
        reset(&entries);
    }

    #[test]
    fn global_action_values_are_inherited_by_tab_overrides() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        state::publish(
            998,
            state::WindowSnapshot {
                private: false,
                tabs: vec![elaris_extensions::browser::TabInfo {
                    id: 7,
                    window_id: 998,
                    index: 0,
                    active: true,
                    pinned: false,
                    highlighted: true,
                    audible: false,
                    muted: false,
                    discarded: false,
                    private: false,
                    loading: false,
                    url: "https://example.com".into(),
                    pending_url: None,
                    title: "Example".into(),
                    favicon_url: None,
                    opener_tab_id: None,
                }],
            },
        );
        let extension = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let set = |method: &str, args: Value| {
            handle(
                extension,
                &json!({"op":"host","api":"action","method":method,"args":[args]}).to_string(),
            )
        };
        assert_eq!(set("setTitle", json!({"title":"Global"})), r#"{"ok":null}"#);
        assert_eq!(
            set("setTitle", json!({"title":"Tab","tabId":7})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            details(extension, None).unwrap().title.as_deref(),
            Some("Global")
        );
        assert_eq!(
            details(extension, Some(7)).unwrap().title.as_deref(),
            Some("Tab")
        );
        assert_eq!(
            details(extension, Some(8)).unwrap().title.as_deref(),
            Some("Global")
        );
        let _ = state::retire(998);
    }

    #[test]
    fn enabled_state_inherits_globally_and_a_tab_override_can_disable_the_action() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        state::publish(
            998,
            state::WindowSnapshot {
                private: false,
                tabs: vec![elaris_extensions::browser::TabInfo {
                    id: 7,
                    window_id: 998,
                    index: 0,
                    active: true,
                    pinned: false,
                    highlighted: true,
                    audible: false,
                    muted: false,
                    discarded: false,
                    private: false,
                    loading: false,
                    url: "https://example.com".into(),
                    pending_url: None,
                    title: "Example".into(),
                    favicon_url: None,
                    opener_tab_id: None,
                }],
            },
        );
        let extension = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let set = |method: &str, args: Value| {
            handle(
                extension,
                &json!({"op":"host","api":"action","method":method,"args":[args]}).to_string(),
            )
        };
        assert!(is_enabled(extension, Some(7)));
        assert_eq!(set("disable", json!(7)), r#"{"ok":null}"#);
        assert!(!is_enabled(extension, Some(7)));
        assert!(is_enabled(extension, None));
        assert!(is_enabled(extension, Some(8)));
        assert_eq!(set("enable", json!(7)), r#"{"ok":null}"#);
        assert!(is_enabled(extension, Some(7)));
        let _ = state::retire(998);
    }

    #[test]
    fn invalid_icon_paths_and_unknown_extensions_are_refused() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let request = json!({"op":"host","api":"action","method":"setIcon","args":[{"path":"../outside.png"}]});
        assert!(
            handle("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", &request.to_string())
                .contains("Invalid icon path")
        );
        assert!(
            handle("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", &request.to_string())
                .contains("invalidated")
        );
    }

    #[test]
    fn action_badges_parse_css_colors_and_reject_invalid_colors() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let extension = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let set = |method: &str, value: Value| {
            handle(
                extension,
                &json!({"op":"host","api":"action","method":method,"args":[{"color":value}]})
                    .to_string(),
            )
        };
        assert_eq!(
            set("setBadgeBackgroundColor", json!("#abc")),
            r#"{"ok":null}"#
        );
        assert_eq!(
            handle(
                extension,
                r#"{"op":"host","api":"action","method":"getBadgeBackgroundColor","args":[]}"#
            ),
            r#"{"ok":[170,187,204,255]}"#
        );
        assert_eq!(
            set("setBadgeTextColor", json!("rgba(10, 20, 30, 0.5)")),
            r#"{"ok":null}"#
        );
        assert_eq!(
            handle(
                extension,
                r#"{"op":"host","api":"action","method":"getBadgeTextColor","args":[]}"#
            ),
            r#"{"ok":[10,20,30,128]}"#
        );
        assert!(set("setBadgeTextColor", json!("not-a-color")).contains("Invalid color"));
        assert!(set("setBadgeTextColor", json!([10, 20, 30])).contains("Invalid color"));
        assert!(set("setBadgeTextColor", json!([10, 20, 30, 0])).contains("transparent"));
        assert_eq!(
            parse_color(&json!("aliceblue")).unwrap(),
            json!([240, 248, 255, 255])
        );
        assert_eq!(
            parse_color(&json!("hsl(120 100% 50%)")).unwrap(),
            json!([0, 255, 0, 255])
        );
        assert!(parse_color(&json!("oklab(0.5 0.1 0.1)")).is_ok());
    }

    #[test]
    fn action_tab_overrides_validate_tabs_and_do_not_change_global_popup() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        state::publish(
            998,
            state::WindowSnapshot {
                private: false,
                tabs: vec![elaris_extensions::browser::TabInfo {
                    id: 7,
                    window_id: 998,
                    index: 0,
                    active: true,
                    pinned: false,
                    highlighted: true,
                    audible: false,
                    muted: false,
                    discarded: false,
                    private: false,
                    loading: false,
                    url: "https://example.com".into(),
                    pending_url: None,
                    title: "Example".into(),
                    favicon_url: None,
                    opener_tab_id: None,
                }],
            },
        );
        let extension = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let request = |method: &str, value: Value| {
            handle(
                extension,
                &json!({"op":"host","api":"action","method":method,"args":[value]}).to_string(),
            )
        };
        assert_eq!(
            request("setPopup", json!({"popup":"tab.html","tabId":7})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            request("getPopup", json!({"tabId":7})),
            r#"{"ok":"tab.html"}"#
        );
        assert_eq!(
            handle(
                extension,
                r#"{"op":"host","api":"action","method":"getPopup","args":[]}"#
            ),
            r#"{"ok":"popup.html"}"#
        );
        assert_eq!(
            request("setBadgeText", json!({"text":"Global"})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            request("setBadgeText", json!({"text":"Tab","tabId":7})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            request("setBadgeText", json!({"text":null,"tabId":7})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            request("getBadgeText", json!({"tabId":7})),
            r#"{"ok":"Global"}"#
        );
        assert_eq!(
            request("setBadgeText", json!({"text":null})),
            r#"{"ok":null}"#
        );
        assert_eq!(
            handle(
                extension,
                r#"{"op":"host","api":"action","method":"getBadgeText","args":[]}"#
            ),
            r#"{"ok":""}"#
        );
        assert_eq!(
            details(extension, None).unwrap().popup.unwrap(),
            Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/popup.html".into())
        );
        assert_eq!(
            details(extension, Some(7)).unwrap().popup.unwrap(),
            Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/tab.html".into())
        );
        assert!(request("disable", json!(8)).contains("No tab with id"));
        let _ = state::retire(998);
    }

    #[test]
    fn icon_path_selection_prefers_a_size_that_does_not_need_upscaling() {
        assert_eq!(
            select_icon_path(&json!({"16":"small.png","32":"medium.png","64":"large.png"})),
            Some("medium.png")
        );
        assert_eq!(
            select_icon_path(&json!({"16":"small.png","24":"large.png"})),
            Some("large.png")
        );
    }

    #[test]
    fn image_data_icons_encode_array_and_indexed_typed_array_payloads() {
        let array = json!({"width":1,"height":1,"data":[1,2,3,4]});
        let encoded = encode_image_data(&array).unwrap();
        assert_eq!(&encoded[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(encoded[16..20].try_into().unwrap()), 1);
        assert_eq!(u32::from_be_bytes(encoded[20..24].try_into().unwrap()), 1);

        let indexed = json!({"width":1,"height":1,"data":{"0":1,"1":2,"2":3,"3":4}});
        assert_eq!(encode_image_data(&indexed).unwrap(), encoded);
    }

    #[test]
    fn image_data_icons_reject_oversized_or_malformed_pixels() {
        assert!(encode_image_data(&json!({"width":1025,"height":1,"data":[]})).is_err());
        assert!(encode_image_data(&json!({"width":1,"height":1,"data":[1,2,3]})).is_err());
        assert!(encode_image_data(&json!({"width":1,"height":1,"data":[1,2,3,256]})).is_err());
        assert!(encode_image_data(&json!({"32":{"width":1,"height":1,"data":[1,2,3,4]}})).is_ok());
    }

    #[test]
    fn set_icon_persists_encoded_image_data_in_browser_owned_state() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let extension = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let response = handle(
            extension,
            &json!({
                "op":"host",
                "api":"action",
                "method":"setIcon",
                "args":[{"imageData":{"width":1,"height":1,"data":[1,2,3,4]}}]
            })
            .to_string(),
        );
        assert_eq!(response, r#"{"ok":null}"#);
        let icon = details(extension, None).unwrap().icon_data.unwrap();
        assert_eq!(&icon[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn open_popup_requires_a_trusted_recent_action_gesture_and_correlated_request() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        assert!(
            handle(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                r#"{"op":"host","api":"action","method":"openPopup","args":[],"trusted":false}"#
            )
            .contains("cannot open")
        );
        assert!(
            handle(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                r#"{"op":"host","api":"action","method":"openPopup","args":[],"trusted":true,"contextId":1,"requestId":2}"#
            )
            .contains("recent action click")
        );
    }

    #[test]
    fn open_popup_queues_for_the_focused_window_and_returns_a_deferred_result() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let window = 999;
        state::publish(
            window,
            state::WindowSnapshot {
                private: false,
                tabs: Vec::new(),
            },
        );
        let _ = state::focused_event(Some(window), false);
        state::mark_action_gesture("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1, window, 7);

        let response = handle(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            r#"{"op":"host","api":"action","method":"openPopup","args":[],"trusted":true,"contextId":71,"requestId":82}"#,
        );
        let answer: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(answer["ok"]["pending"], true);
        assert_eq!(
            state::take_actions(window),
            [state::Action::OpenPopup {
                extension: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                context: 71,
                request: 82,
                tab: 7,
            }]
        );
        let _ = state::retire(window);
    }

    #[test]
    fn open_popup_is_refused_if_focus_moves_to_another_window() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let clicked_window = 997;
        let newly_focused_window = 996;
        for window in [clicked_window, newly_focused_window] {
            state::publish(
                window,
                state::WindowSnapshot {
                    private: false,
                    tabs: Vec::new(),
                },
            );
        }
        let _ = state::focused_event(Some(clicked_window), false);
        state::mark_action_gesture("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1, clicked_window, 7);
        let _ = state::focused_event(Some(newly_focused_window), false);

        let response = handle(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            r#"{"op":"host","api":"action","method":"openPopup","args":[],"trusted":true,"contextId":71,"requestId":82}"#,
        );
        assert!(response.contains("no longer focused"));
        assert!(state::take_actions(clicked_window).is_empty());
        assert!(state::take_actions(newly_focused_window).is_empty());
        let _ = state::retire(clicked_window);
        let _ = state::retire(newly_focused_window);
    }

    #[test]
    fn open_popup_gesture_is_invalidated_when_the_extension_generation_changes() {
        let _guard = crate::browser_extensions::TEST_LOCK.lock().unwrap();
        reset_store();
        let window = 995;
        state::publish(
            window,
            state::WindowSnapshot {
                private: false,
                tabs: Vec::new(),
            },
        );
        let _ = state::focused_event(Some(window), false);
        state::mark_action_gesture("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1, window, 7);
        let mut entries = state::extensions();
        entries[0].generation = 2;
        state::set_extensions(entries);

        let response = handle(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            r#"{"op":"host","api":"action","method":"openPopup","args":[],"trusted":true,"contextId":71,"requestId":82}"#,
        );
        assert!(response.contains("recent action click"));
        assert!(state::take_actions(window).is_empty());
        let _ = state::retire(window);
    }
}
