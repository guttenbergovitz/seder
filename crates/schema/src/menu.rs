//! Navigation menus: one tree of links and headings in a `menu` field (ADR 0104).

use crate::{
    localisation::LocalesConfig, rich_text::RecordCard, validate::FieldError,
    value::is_valid_web_url, FieldAdmin,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Most items one menu holds.
pub const MAX_MENU_ITEMS: usize = 200;
/// Largest `max_depth` a schema may declare.
pub const MAX_MENU_DEPTH: usize = 5;
const MAX_LABEL: usize = 200;
const MAX_URL: usize = 2_048;
const ITEM_KEYS: [&str; 6] = ["label", "record", "url", "new_tab", "locales", "children"];

/// Options of a `menu` field.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MenuField {
    /// Whether the menu needs at least one item.
    #[serde(default)]
    pub required: bool,
    /// Optional admin editor presentation overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<FieldAdmin>,
    /// Types whose records items may link to. Empty refuses such items.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<String>,
    /// Levels of items, from 1 to [`MAX_MENU_DEPTH`].
    #[serde(default = "MenuField::default_max_depth")]
    pub max_depth: usize,
}

impl MenuField {
    const fn default_max_depth() -> usize {
        3
    }
}

/// What a site needs to link to a public record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuTarget {
    /// The record's label, used when the item has none.
    pub label: String,
    /// The record's slug, if its type has one.
    pub slug: Option<String>,
}

fn error(path: String, message: impl Into<String>) -> FieldError {
    FieldError {
        path,
        message: message.into(),
    }
}

/// Validates a stored menu.
///
/// # Errors
///
/// Returns a [`FieldError`] for the first broken rule.
pub fn validate(
    menu: &Value,
    path: &str,
    field: &MenuField,
    locales: Option<&LocalesConfig>,
) -> Result<(), FieldError> {
    let mut left = MAX_MENU_ITEMS;
    validate_items(menu, path, field, locales, 1, &mut left)?;
    if field.required && left == MAX_MENU_ITEMS {
        return Err(error(path.to_string(), "the menu needs at least one item"));
    }
    Ok(())
}

fn validate_items(
    items: &Value,
    path: &str,
    field: &MenuField,
    locales: Option<&LocalesConfig>,
    depth: usize,
    left: &mut usize,
) -> Result<(), FieldError> {
    let Some(items) = items.as_array() else {
        return Err(error(path.to_string(), "expected a list of menu items"));
    };
    if depth > field.max_depth && !items.is_empty() {
        return Err(error(
            path.to_string(),
            format!("the menu has more than {} levels", field.max_depth),
        ));
    }
    for (index, item) in items.iter().enumerate() {
        let path = format!("{path}[{index}]");
        *left = left.checked_sub(1).ok_or_else(|| {
            error(
                path.clone(),
                format!("a menu holds at most {MAX_MENU_ITEMS} items"),
            )
        })?;
        validate_item(item, &path, field, locales)?;
        if let Some(children) = item.get("children") {
            let path = format!("{path}.children");
            validate_items(children, &path, field, locales, depth + 1, left)?;
        }
    }
    Ok(())
}

fn validate_item(
    item: &Value,
    path: &str,
    field: &MenuField,
    locales: Option<&LocalesConfig>,
) -> Result<(), FieldError> {
    let Some(item) = item.as_object() else {
        return Err(error(path.to_string(), "expected a menu item"));
    };
    if let Some(key) = item.keys().find(|key| !ITEM_KEYS.contains(&key.as_str())) {
        return Err(error(format!("{path}.{key}"), "unknown menu item key"));
    }
    if let Some(record) = item.get("record") {
        validate_record(record, &format!("{path}.record"), field)?;
    }
    if let Some(url) = item.get("url") {
        if item.contains_key("record") {
            return Err(error(
                format!("{path}.url"),
                "an item links to a record or to an address, not to both",
            ));
        }
        if !url.as_str().is_some_and(is_menu_url) {
            return Err(error(
                format!("{path}.url"),
                "expected an http, https, mailto or tel address, a path such as /contact or a fragment such as #prices",
            ));
        }
    }
    let is_link = item.contains_key("record") || item.contains_key("url");
    match item.get("new_tab") {
        None => {}
        Some(Value::Bool(new_tab)) if is_link || !new_tab => {}
        Some(Value::Bool(_)) => {
            return Err(error(
                format!("{path}.new_tab"),
                "only a link can open a tab",
            ));
        }
        Some(_) => return Err(error(format!("{path}.new_tab"), "expected true or false")),
    }
    let has_children = item
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| !children.is_empty());
    let optional = item.contains_key("record") && !has_children;
    validate_label(
        item.get("label"),
        &format!("{path}.label"),
        optional,
        locales,
    )?;
    match item.get("locales") {
        None => Ok(()),
        Some(value) => validate_exception(value, &format!("{path}.locales"), locales),
    }
}

fn validate_record(record: &Value, path: &str, field: &MenuField) -> Result<(), FieldError> {
    let text = |key: &str| record.get(key).and_then(Value::as_str);
    let (Some(record_type), Some(true), Some(2)) = (
        text("type"),
        text("id").map(|id| !id.trim().is_empty()),
        record.as_object().map(Map::len),
    ) else {
        return Err(error(
            path.to_string(),
            "expected the type and id of a record",
        ));
    };
    if !field.records.iter().any(|allowed| allowed == record_type) {
        return Err(error(
            format!("{path}.type"),
            format!("records of type '{record_type}' are not allowed in this menu"),
        ));
    }
    Ok(())
}

fn validate_label(
    label: Option<&Value>,
    path: &str,
    optional: bool,
    locales: Option<&LocalesConfig>,
) -> Result<(), FieldError> {
    let check = |text: &Value, path: &str| match text.as_str() {
        Some(text) if text.trim().is_empty() => Err(error(path.to_string(), "the label is empty")),
        Some(text) if text.chars().count() > MAX_LABEL => Err(error(
            path.to_string(),
            format!("a label has at most {MAX_LABEL} characters"),
        )),
        Some(_) => Ok(()),
        None => Err(error(path.to_string(), "expected a text")),
    };
    match (label, locales) {
        (None, _) if optional => Ok(()),
        (None, _) => Err(error(
            path.to_string(),
            "a label is required unless the item links to a record and has no items below it",
        )),
        (Some(Value::Object(texts)), Some(locales)) => {
            for (locale, text) in texts {
                let path = format!("{path}.{locale}");
                if !locales.is_supported(locale) {
                    return Err(error(path, "not a configured language"));
                }
                check(text, &path)?;
            }
            if !optional && !texts.contains_key(&locales.default) {
                return Err(error(
                    format!("{path}.{}", locales.default),
                    "a label in the default language is required",
                ));
            }
            Ok(())
        }
        (Some(label), _) => check(label, path),
    }
}

fn validate_exception(
    value: &Value,
    path: &str,
    locales: Option<&LocalesConfig>,
) -> Result<(), FieldError> {
    let Some(locales) = locales else {
        return Err(error(path.to_string(), "the schema declares no languages"));
    };
    let single = value.as_object().filter(|rule| rule.len() == 1);
    let Some((key, Value::Array(names))) = single.and_then(|rule| rule.iter().next()) else {
        return Err(error(
            path.to_string(),
            "expected 'only' or 'except' with a list",
        ));
    };
    if key != "only" && key != "except" {
        return Err(error(
            format!("{path}.{key}"),
            "expected 'only' or 'except'",
        ));
    }
    if names.is_empty() {
        return Err(error(format!("{path}.{key}"), "name at least one language"));
    }
    let known = |name: &Value| name.as_str().is_some_and(|name| locales.is_supported(name));
    match names.iter().position(|name| !known(name)) {
        Some(index) => Err(error(
            format!("{path}.{key}[{index}]"),
            "not a configured language",
        )),
        None => Ok(()),
    }
}

/// An address an editor may type: a web, mail or phone address, a path or a fragment.
fn is_menu_url(url: &str) -> bool {
    if url.len() > MAX_URL
        || url.contains('\\')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let after = |scheme: &str| {
        url.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
            && url.len() > scheme.len()
    };
    (url.starts_with('/') && !url.starts_with("//"))
        || (url.starts_with('#') && url.len() > 1)
        || after("mailto:")
        || after("tel:")
        || is_valid_web_url(url)
}

/// Records the items link to, in menu order. Malformed items are skipped; validation
/// reports them.
#[must_use]
pub fn references(menu: &Value, path: &str) -> Vec<RecordCard> {
    fn collect(items: &Value, path: &str, found: &mut Vec<RecordCard>) {
        for (index, item) in items.as_array().into_iter().flatten().enumerate() {
            let path = format!("{path}[{index}]");
            if let Some((record_type, id)) = target(item) {
                found.push(RecordCard {
                    path: format!("{path}.record.id"),
                    record_type: record_type.to_string(),
                    id: id.to_string(),
                });
            }
            collect(&item["children"], &format!("{path}.children"), found);
        }
    }
    let mut found = Vec::new();
    collect(menu, path, &mut found);
    found
}

fn target(item: &Value) -> Option<(&str, &str)> {
    let record = item.get("record")?;
    Some((record["type"].as_str()?, record["id"].as_str()?))
}

/// The finished menu for `locale`: hidden items are gone, labels are plain texts, and items
/// whose record `find` does not return are left out or stay as headings (ADR 0104).
#[must_use]
pub fn resolve(
    menu: &Value,
    locale: Option<&str>,
    locales: Option<&LocalesConfig>,
    find: &dyn Fn(&str, &str) -> Option<MenuTarget>,
) -> Vec<Value> {
    let locale = locale.or(locales.map(|locales| locales.default.as_str()));
    menu.as_array()
        .into_iter()
        .flatten()
        .filter(|item| is_shown(item, locale))
        .filter_map(|item| {
            let children = resolve(&item["children"], locale, locales, find);
            let own = own_label(item, locale, locales);
            let mut entry = Map::new();
            if let Some((record_type, id)) = target(item) {
                if let Some(found) = find(record_type, id) {
                    entry.insert("kind".into(), "record".into());
                    entry.insert("label".into(), own.unwrap_or(&found.label).into());
                    let mut record = json!({"type": record_type, "id": id});
                    if let Some(slug) = found.slug {
                        record["slug"] = slug.into();
                    }
                    entry.insert("record".into(), record);
                }
            } else if let Some(url) = item["url"].as_str() {
                entry.insert("kind".into(), "url".into());
                entry.insert("label".into(), own?.into());
                entry.insert("url".into(), url.into());
            }
            if entry.is_empty() {
                if children.is_empty() {
                    return None;
                }
                entry.insert("kind".into(), "heading".into());
                entry.insert("label".into(), own?.into());
            } else if item["new_tab"] == true {
                entry.insert("new_tab".into(), true.into());
            }
            entry.insert("children".into(), children.into());
            Some(Value::Object(entry))
        })
        .collect()
}

fn is_shown(item: &Value, locale: Option<&str>) -> bool {
    let named = |rule: &str| {
        item["locales"][rule]
            .as_array()
            .map(|names| names.iter().any(|name| name.as_str() == locale))
    };
    named("only").unwrap_or(true) && !named("except").unwrap_or(false)
}

fn own_label<'a>(
    item: &'a Value,
    locale: Option<&str>,
    locales: Option<&LocalesConfig>,
) -> Option<&'a str> {
    let label = &item["label"];
    label.as_str().or_else(|| {
        let locale = locale?;
        std::iter::once(locale)
            .chain(locales?.fallback_chain(locale))
            .find_map(|locale| label[locale].as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> MenuField {
        serde_json::from_value(json!({"records": ["pages"]})).unwrap()
    }

    fn locales() -> LocalesConfig {
        serde_json::from_value(json!({
            "default": "en", "supported": ["en", "de", "at", "pl"], "fallbacks": {"at": ["de"]}
        }))
        .unwrap()
    }

    fn check(menu: &Value) -> Result<(), String> {
        validate(menu, "items", &field(), Some(&locales()))
            .map_err(|error| format!("{}: {}", error.path, error.message))
    }

    fn page(id: &str) -> Value {
        json!({"type": "pages", "id": id})
    }

    #[test]
    fn accepts_every_kind_of_item() {
        for url in [
            "/contact",
            "#prices",
            "https://x.example/a?b#c",
            "MAILTO:a@b.example",
            "tel:+48123",
        ] {
            assert_eq!(check(&json!([{"label": "x", "url": url}])), Ok(()), "{url}");
        }
        let menu = json!([
            {"record": page("a"), "new_tab": true, "locales": {"except": ["pl"]}},
            {"label": {"en": "Company"}, "children": [
                {"label": {"de": "Nur hier"}, "record": page("b"), "locales": {"only": ["de"]}}
            ]}
        ]);
        assert_eq!(check(&menu), Ok(()));
        let found = references(&menu, "items");
        let paths: Vec<_> = found.iter().map(|card| card.path.as_str()).collect();
        assert_eq!(
            paths,
            ["items[0].record.id", "items[1].children[0].record.id"]
        );
    }

    #[test]
    fn refuses_broken_items() {
        let deep = json!([{"label": "1", "children": [{"label": "2", "children": [
            {"label": "3", "children": [{"label": "4"}]}]}]}]);
        let many: Vec<Value> = vec![json!({"label": "x"}); MAX_MENU_ITEMS + 1];
        for (menu, expected) in [
            (json!({}), "items: expected a list"),
            (json!(["x"]), "items[0]: expected a menu item"),
            (
                json!([{"label": "x", "icon": "y"}]),
                "items[0].icon: unknown",
            ),
            (
                json!([{"label": "x", "url": "/a", "record": page("a")}]),
                "not to both",
            ),
            (
                json!([{"label": "x", "record": {"type": "users", "id": "a"}}]),
                "not allowed",
            ),
            (
                json!([{"label": "x", "record": {"type": "pages"}}]),
                "type and id",
            ),
            (json!([{"label": "x", "new_tab": true}]), "only a link"),
            (json!([{}]), "items[0].label: a label is required"),
            (
                json!([{"record": page("a"), "children": [{"label": "x"}]}]),
                "a label is required",
            ),
            (json!([{"label": " "}]), "is empty"),
            (
                json!([{"label": {"de": "x"}}]),
                "items[0].label.en: a label in the default",
            ),
            (
                json!([{"label": {"en": "x", "fr": "x"}}]),
                "label.fr: not a configured",
            ),
            (
                json!([{"label": "x", "locales": {"only": ["fr"]}}]),
                "only[0]: not a configured",
            ),
            (
                json!([{"label": "x", "locales": {"only": []}}]),
                "at least one language",
            ),
            (
                json!([{"label": "x", "locales": {"only": ["de"], "except": ["pl"]}}]),
                "'only' or 'except'",
            ),
            (deep, "more than 3 levels"),
            (json!(many), "at most 200 items"),
        ] {
            let message = check(&menu).unwrap_err();
            assert!(
                message.contains(expected),
                "expected '{expected}' in: {message}"
            );
        }
        for url in [
            "javascript:alert(1)",
            "//evil.example",
            "contact",
            "/a b",
            "/\\evil",
            "#",
            "mailto:",
            "",
        ] {
            assert!(
                check(&json!([{"label": "x", "url": url}])).is_err(),
                "{url}"
            );
        }
        let without = validate(&json!([{"label": {"en": "x"}}]), "items", &field(), None);
        assert!(without.is_err(), "no languages are configured");
    }

    #[test]
    fn resolves_languages_and_missing_records() {
        let menu = json!([
            {"record": page("a")},
            {"label": {"en": "Offer", "de": "Angebot"}, "record": page("gone"), "children": [
                {"label": "Jobs", "url": "https://jobs.example", "new_tab": true},
                {"record": page("gone")}
            ]},
            {"label": "Polish only", "url": "/pl", "locales": {"only": ["pl"]}},
            {"label": "Hidden", "locales": {"except": ["at"]}, "children": [{"label": "x", "url": "/x"}]},
            {"label": "Empty", "children": [{"record": page("gone")}]}
        ]);
        let find = |record_type: &str, id: &str| {
            (record_type == "pages" && id == "a").then(|| MenuTarget {
                label: "Start".into(),
                slug: Some("start".into()),
            })
        };
        let austrian = resolve(&menu, Some("at"), Some(&locales()), &find);
        assert_eq!(
            Value::from(austrian),
            json!([
                {"kind": "record", "label": "Start", "children": [],
                 "record": {"type": "pages", "id": "a", "slug": "start"}},
                {"kind": "heading", "label": "Angebot", "children": [
                    {"kind": "url", "label": "Jobs", "url": "https://jobs.example",
                     "new_tab": true, "children": []}
                ]}
            ])
        );
        let labels = |locale| -> Vec<Value> {
            resolve(&menu, locale, Some(&locales()), &find)
                .into_iter()
                .map(|item| item["label"].clone())
                .collect()
        };
        assert_eq!(
            labels(Some("pl")),
            ["Start", "Offer", "Polish only", "Hidden"]
        );
        assert_eq!(labels(None), ["Start", "Offer", "Hidden"]);
    }
}
