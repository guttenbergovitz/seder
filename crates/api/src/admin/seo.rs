use super::{
    field_errors,
    ui::{escape_html, labelled_field, FieldFeedback},
};
use schema::seo::{Key, Resolved};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fmt::Write as _;

const SEARCH_FIELDS: [(Key, &str, Option<usize>); 2] = [
    (Key::Title, "SEO title", Some(60)),
    (Key::Description, "Meta description", Some(160)),
];

const SOCIAL_FIELDS: [(Key, &str, Option<usize>); 2] = [
    (Key::OgTitle, "Social title", None),
    (Key::OgDescription, "Social description", None),
];

pub(super) fn form_values(fields: &HashMap<String, String>) -> Map<String, Value> {
    Key::ALL
        .into_iter()
        .filter_map(|key| {
            let name = key.name();
            let text = fields.get(&format!("seo.{name}"))?;
            if text.trim().is_empty() {
                return None;
            }
            let value = if key.is_directive() {
                text.parse::<bool>()
                    .map_or_else(|_| Value::from(text.as_str()), Value::Bool)
            } else {
                Value::from(text.trim())
            };
            Some((name.to_string(), value))
        })
        .collect()
}

pub(super) fn render(
    html: &mut String,
    record_type: &str,
    record_id: Option<&str>,
    data: Option<&Value>,
    resolved: &Resolved,
    errors: &[String],
) {
    let path = schema::seo::public_path(record_type, "seo-preview");
    let _ = write!(
        html,
        "<div class='ui-stack seo-editor' data-seo-editor data-seo-url='/admin{}'><input type='hidden' name='__seo_record_id' value='{}'>",
        escape_html(&path),
        escape_html(record_id.unwrap_or_default()),
    );
    let _ = write!(
        html,
        "<section class='ui-box ui-box--raised ui-stack u-gap-small seo-search' aria-labelledby='seo-preview-title'><div class='ui-cluster ui-cluster--spread u-gap-small'><h3 id='seo-preview-title'>Search result preview</h3><span class='field-note'>Approximation</span></div><p class='seo-search-address' data-seo-result='canonical'>{}</p><p class='seo-search-title' data-seo-result='title'>{}</p><p class='seo-search-description' data-seo-result='description'>{}</p><p class='field-note' data-seo-preview-status role='status'></p></section><p class='field-note'>Leave a field blank to inherit its value. Character counts are guidance.</p>",
        escape_html(resolved_text(resolved, Key::Canonical).unwrap_or("Available after saving")),
        escape_html(resolved_text(resolved, Key::Title).unwrap_or("No title yet")),
        escape_html(resolved_text(resolved, Key::Description).unwrap_or("No description yet")),
    );
    let overrides = data
        .and_then(|data| data.get("seo"))
        .and_then(Value::as_object);
    html.push_str("<div class='ui-stack'>");
    for (key, label, count) in SEARCH_FIELDS {
        render_text(html, key, label, count, overrides, resolved, errors);
    }
    let invalid = |keys: &[Key]| {
        errors.iter().any(|message| {
            keys.iter()
                .any(|key| message.starts_with(&format!("seo.{}:", key.name())))
        })
    };
    let _ = write!(
        html,
        "</div><details class='ui-details seo-details'{}><summary>Canonical URL and indexing</summary><div class='ui-stack'>",
        if invalid(&[Key::Canonical, Key::Noindex, Key::Nofollow]) { " open" } else { "" },
    );
    render_text(
        html,
        Key::Canonical,
        "Canonical URL",
        None,
        overrides,
        resolved,
        errors,
    );
    for (key, label) in [
        (Key::Noindex, "Prevent indexing"),
        (Key::Nofollow, "Ask crawlers not to follow links"),
    ] {
        let name = key.name();
        let inherited = resolved
            .values
            .get(name)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let explicit = overrides
            .and_then(|data| data.get(name))
            .and_then(Value::as_bool);
        let id = format!("seo-{name}");
        let path = format!("seo.{name}");
        let hint = format!("{id}-hint");
        let feedback = FieldFeedback::with_descriptions(
            &id,
            None,
            field_errors(errors, &path, false),
            &[&hint],
        );
        html.push_str(&labelled_field(&id, label, "", ""));
        let _ = write!(
            html,
            "<select id='{id}' name='{path}' data-seo-input='{name}'{}><option value=''{}>Use default</option><option value='true'{}>Yes</option><option value='false'{}>No</option></select><small class='field-note' id='{hint}' data-seo-inherited='{name}'{}>Inherited: {}</small>{}</div>",
            feedback.attributes,
            if explicit.is_none() {" selected"} else {""},
            if explicit == Some(true) {" selected"} else {""},
            if explicit == Some(false) {" selected"} else {""},
            if explicit.is_some() {" hidden"} else {""},
            if inherited {"Yes"} else {"No"},
            feedback.markup,
        );
    }
    let _ = write!(
        html,
        "</div></details><details class='ui-details seo-details'{}><summary>Social sharing</summary><div class='ui-stack'>",
        if invalid(&[Key::OgTitle, Key::OgDescription]) { " open" } else { "" },
    );
    for (key, label, count) in SOCIAL_FIELDS {
        render_text(html, key, label, count, overrides, resolved, errors);
    }
    html.push_str("</div></details></div>");
}

fn resolved_text(resolved: &Resolved, key: Key) -> Option<&str> {
    resolved.values.get(key.name()).and_then(Value::as_str)
}

fn render_text(
    html: &mut String,
    key: Key,
    label: &str,
    guidance: Option<usize>,
    overrides: Option<&Map<String, Value>>,
    resolved: &Resolved,
    errors: &[String],
) {
    let name = key.name();
    let value = overrides
        .and_then(|map| map.get(name))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let inherited = resolved_text(resolved, key).unwrap_or_default();
    let overridden = !value.trim().is_empty();
    let placeholder = if overridden { "" } else { inherited };
    let id = format!("seo-{name}");
    let path = format!("seo.{name}");
    let hint = format!("{id}-hint");
    let count = format!("{id}-count");
    let mut descriptions = vec![hint.as_str()];
    if guidance.is_some() {
        descriptions.push(&count);
    }
    let feedback = FieldFeedback::with_descriptions(
        &id,
        None,
        field_errors(errors, &path, false),
        &descriptions,
    );
    let attributes = format!(
        "id='{id}' name='{path}' data-seo-input='{name}' placeholder='{}'{}",
        escape_html(placeholder),
        feedback.attributes,
    );
    html.push_str(&labelled_field(&id, label, "", ""));
    if matches!(key, Key::Description | Key::OgDescription) {
        let _ = write!(
            html,
            "<textarea rows='3' {attributes}>{}</textarea>",
            escape_html(value)
        );
    } else {
        let _ = write!(
            html,
            "<input type='text' {attributes} value='{}'{}>",
            escape_html(value),
            if key == Key::Canonical {
                " inputmode='url'"
            } else {
                ""
            }
        );
    }
    let _ = write!(
        html,
        "<div class='ui-cluster u-gap-small seo-field-meta'><small class='field-note seo-inherited' id='seo-{name}-hint' data-seo-inherited='{name}'{}>Inherited</small>",
        if overridden || inherited.is_empty() { " hidden" } else { "" },
    );
    if let Some(guidance) = guidance {
        let count = if overridden { value } else { inherited }.chars().count();
        let _ = write!(
            html,
            "<small class='field-note seo-counter' id='seo-{name}-count' data-seo-counter='{name}' data-guidance='{guidance}'>{count} / {guidance} characters</small>",
        );
    }
    html.push_str("</div>");
    html.push_str(&feedback.markup);
    html.push_str("</div>");
}
