use super::{
    schedule,
    ui::{
        self, action, escape_html, icon_action, labelled_field, ButtonVariant, FieldFeedback, Icon,
    },
    ReferenceSource,
};
use application::{Publication, PublicationStatus};
use schema::{
    validate::{MAX_COLLECTION_ITEMS, MAX_SELECT_ITEMS},
    value::{datetime_to_input, datetime_to_zone_input, is_valid_date_to},
    BlockVariant, BlockVariants, DatePrecision, Field, FieldMap,
};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt::Write as _;

pub(super) fn render_editor_field(
    page: &mut String,
    name: &str,
    field: &Field,
    current: Option<&Value>,
    derived: Option<&Value>,
    errors: &[String],
) {
    render_editor_field_with_readonly(page, name, field, current, derived, errors, false);
}

pub(super) fn render_editor_field_with_readonly(
    page: &mut String,
    name: &str,
    field: &Field,
    current: Option<&Value>,
    derived: Option<&Value>,
    errors: &[String],
    force_readonly: bool,
) {
    let label = display_label(name, field);
    let control = EditorField::new(name, &label, field, errors);
    match field {
        _ if force_readonly || field.admin().is_some_and(|admin| admin.readonly) => {
            render_readonly_field(page, &control, field, current.or(derived));
        }
        Field::Collection {
            fields,
            limit,
            admin,
            ..
        } => render_collection_editor(
            page,
            &control,
            fields,
            limit.unwrap_or(MAX_COLLECTION_ITEMS),
            current,
            admin.as_ref().and_then(|admin| admin.display).is_some(),
        ),
        Field::Block { blocks, limit, .. } => render_block_editor(
            page,
            &control,
            blocks,
            limit.unwrap_or(MAX_COLLECTION_ITEMS),
            current,
        ),
        _ => render_field_with_fallback(page, &control, field, current, derived),
    }
}

/// The editor label, escaped for HTML (ADR 0054).
pub(super) fn display_label(key: &str, field: &Field) -> String {
    field
        .admin()
        .and_then(|admin| admin.label.as_deref())
        .map_or_else(|| field_label(key), escape_html)
}

pub(super) struct EditorField<'a> {
    name: &'a str,
    label: &'a str,
    errors: &'a [String],
    feedback: FieldFeedback,
}

impl<'a> EditorField<'a> {
    pub(super) fn new(name: &'a str, label: &'a str, field: &Field, errors: &'a [String]) -> Self {
        let help = field.admin().and_then(|admin| admin.help.as_deref());
        let include_children = !matches!(
            field,
            Field::Collection { .. } | Field::Block { .. } | Field::Relation { multiple: true, .. }
        );
        Self::with_feedback(name, label, help, errors, include_children)
    }

    pub(super) fn with_feedback(
        name: &'a str,
        label: &'a str,
        help: Option<&str>,
        errors: &'a [String],
        include_children: bool,
    ) -> Self {
        Self {
            name,
            label,
            errors,
            feedback: FieldFeedback::new(
                &escape_html(name),
                help,
                field_errors(errors, name, include_children),
            ),
        }
    }
}

pub(super) fn field_errors<'a>(
    errors: &'a [String],
    name: &'a str,
    include_children: bool,
) -> impl Iterator<Item = &'a str> {
    errors.iter().filter_map(move |error| {
        let (path, message) = editor_field_error(error)?;
        // Schema errors use bracketed indexes while form names use dots.
        let path = path.replace('[', ".").replace(']', "");
        (path == name
            || (include_children
                && path
                    .strip_prefix(name)
                    .is_some_and(|suffix| suffix.starts_with('.'))))
        .then_some(message)
    })
}

pub(super) fn editor_field_error(error: &str) -> Option<(&str, &str)> {
    // Storage reference errors retain the path in their display message.
    if let Some((path, _)) = error
        .strip_prefix("field '")
        .and_then(|error| error.split_once("' references "))
    {
        return Some((path, error));
    }
    error.split_once(": ")
}

/// A read-only field: its value as text, without a control (ADR 0054).
pub(super) fn render_readonly_field(
    page: &mut String,
    control: &EditorField<'_>,
    field: &Field,
    value: Option<&Value>,
) {
    let (tag, text) = match (field, value) {
        (_, None | Some(Value::Null)) => {
            ("p", "<span class='field-note'>Not set</span>".to_string())
        }
        (Field::Select { options, .. }, Some(Value::String(key))) => {
            ("p", escape_html(options.get(key).unwrap_or(key)))
        }
        (_, Some(Value::Bool(true))) => ("p", "Yes".to_string()),
        (_, Some(Value::Bool(false))) => ("p", "No".to_string()),
        (_, Some(Value::String(text))) => ("p", escape_html(text)),
        (_, Some(Value::Number(number))) => ("p", number.to_string()),
        (_, Some(value)) => (
            "pre",
            escape_html(&serde_json::to_string_pretty(value).unwrap_or_default()),
        ),
    };
    let _ = write!(page, "<div class='field field-readonly'><span class='field-label'>{}</span><{tag} class='readonly-value'{}>{text}</{tag}>{}</div>",
        control.label, control.feedback.attributes, control.feedback.markup,
    );
}

/// The Publishing panel's status and state-dependent actions (ADR 0043).
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) fn render_publish_panel(
    record_id: Option<&str>,
    publication: Option<&Publication>,
    csrf_token: &str,
    schedule_feedback: Option<&schedule::Feedback<'_>>,
    review: Option<&super::review::ReviewView>,
) -> (String, String) {
    let status = publication.map(|state| state.status);
    let (key, label, tone, publish) = match status {
        None if record_id.is_none() => ("new", "Not saved", "", "Publish now"),
        None | Some(PublicationStatus::Draft) => ("draft", "Draft", "", "Publish now"),
        Some(PublicationStatus::Published) => (
            "published",
            "Published",
            "badge--success",
            "Publish changes",
        ),
        Some(PublicationStatus::Changed) => (
            "changed",
            "Published · draft pending",
            "badge--accent",
            "Publish changes",
        ),
    };
    let has_scheduled_release =
        publication.is_some_and(|state| state.schedule.publish_at.is_some());
    let allow_clean_publish = if has_scheduled_release {
        " data-allow-clean-publish"
    } else {
        ""
    };
    let publish_hidden = if status == Some(PublicationStatus::Published) && !has_scheduled_release {
        " hidden"
    } else {
        ""
    };
    let mut html = format!(
        "<aside id='publishing' class='ui-box ui-stack publish-card' aria-labelledby='publishing-title' data-publish-panel data-status='{key}'><div class='ui-stack u-gap-small'><div class='publish-card__header'><h2 id='publishing-title'>Publishing</h2><button type='button' class='nav-pane__icon-btn publish-card__collapse' data-rail-toggle aria-expanded='true' aria-controls='editor-rail' aria-label='Collapse publishing panel' title='Collapse publishing panel'>{}</button></div><span class='badge {tone}'>{label}</span><div role='status' data-editor-dirty></div></div><div class='ui-stack u-gap-small publish-actions'>{}{}</div>",
        ui::icon(Icon::Close),
        action(ButtonVariant::Secondary, "Save draft", Some(Icon::Save), true, "", " form='editor-form' name='__intent' value='save' data-save-draft"),
        action(ButtonVariant::Primary, publish, Some(Icon::Check), true, "", &format!(" form='editor-form' name='__intent' value='publish' data-publish{publish_hidden}{allow_clean_publish}")),
    );
    if let Some(view) = review {
        html.push_str(&super::review::render(view));
    }
    if let Some(state) = publication {
        let latest = state
            .last_published_at
            .as_ref()
            .filter(|time| Some(*time) != state.first_published_at.as_ref());
        if state.first_published_at.is_some() || latest.is_some() {
            let times = [
                ("First published", state.first_published_at.as_ref()),
                ("Last published", latest),
            ];
            html.push_str("<dl class='publish-meta'>");
            for (term, time) in times
                .into_iter()
                .filter_map(|(label, time)| time.map(|time| (label, time)))
            {
                let _ = write!(
                    html,
                    "<dt>{term}</dt><dd><time datetime='{}'>{}</time></dd>",
                    schema::value::rfc3339_from_unix(time).unwrap_or_default(),
                    display_timestamp(time)
                );
            }
            html.push_str("</dl>");
        }
    }
    let Some(id) = record_id else {
        html.push_str("</aside>");
        return (html, String::new());
    };
    let mut dialogs = String::new();
    if let Some(state) = publication {
        dialogs.push_str(&schedule::render(
            &mut html,
            id,
            state,
            csrf_token,
            schedule_feedback,
        ));
    }
    if !matches!(
        status,
        Some(PublicationStatus::Published | PublicationStatus::Changed)
    ) {
        html.push_str("</aside>");
        return (html, dialogs);
    }
    let id = escape_html(id);
    html.push_str("<details class='ui-details publish-management'><summary>Manage publication</summary><div class='ui-stack u-gap-small'>");
    let csrf = escape_html(csrf_token);
    let mut confirm = |action: &str, label: &str, message: &str| {
        html.push_str(&ui::action(
            ButtonVariant::Secondary,
            label,
            None,
            false,
            "",
            &format!(" data-open-dialog='confirm-{action}' aria-haspopup='dialog'"),
        ));
        let dialog_id = format!("confirm-{action}");
        let heading_id = format!("confirm-{action}-heading");
        let body = format!(
            "<form class='ui-dialog__body' method='post' data-publication-action action='/admin/records/{id}/{action}'><input type='hidden' name='csrf_token' value='{csrf}'><h3 id='{heading_id}'>{label}?</h3><p>{message}</p><p data-dirty-confirmation hidden>Unsaved edits on this screen will also be lost.</p><div class='dialog-actions'>{}{}</div></form>",
            ui::action(ButtonVariant::Secondary, "Cancel", None, false, "", " data-close-dialog"),
            ui::button(ButtonVariant::Danger, label, None, true, false),
        );
        dialogs.push_str(&ui::dialog(&dialog_id, "", &heading_id, "", &body));
    };
    if status == Some(PublicationStatus::Changed) {
        confirm(
            "discard",
            "Discard changes",
            "This restores the editor to the published version. Earlier revisions remain in history.",
        );
    }
    if matches!(
        status,
        Some(PublicationStatus::Published | PublicationStatus::Changed)
    ) {
        confirm(
            "unpublish",
            "Unpublish",
            "The page and API entry will become unavailable to the public. The saved draft will remain available to editors. Any active schedule will be cancelled.",
        );
    }
    html.push_str("</div></details></aside>");
    (html, dialogs)
}

pub(super) fn format_field_error(error: &schema::validate::FieldError) -> String {
    if error.path.is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.path, error.message)
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) fn render_scalar_input(
    page: &mut String,
    input_name: &str,
    field: &Field,
    current: Option<&Value>,
    hint: Option<&str>,
    feedback: &str,
) {
    let default = match field {
        Field::Slug { default, .. }
        | Field::Date { default, .. }
        | Field::Datetime { default, .. }
        | Field::Email { default, .. }
        | Field::Url { default, .. } => default.as_ref().map(|value| Value::String(value.clone())),
        Field::Number { default, .. } => default.map(Value::from),
        _ => None,
    };
    let current = current.or(default.as_ref().filter(|_| field.fallback().is_none()));
    let text = current.map_or_default(|value| {
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_string)
    });
    let datetime = match field {
        Field::Datetime {
            timezone: Some(zone),
            ..
        } => datetime_to_zone_input(&text, zone),
        Field::Datetime { .. } => datetime_to_input(&text),
        _ => None,
    };
    let text = datetime.as_deref().unwrap_or(&text);
    // Native controls silently clear invalid values and datetimes finer than milliseconds.
    let input_type = match field {
        Field::Integer { .. } if text.is_empty() || current.is_some_and(Value::is_i64) => "number",
        Field::Number { .. } if text.is_empty() || current.is_some_and(Value::is_number) => {
            "number"
        }
        Field::Date { precision, .. }
            if text.is_empty()
                || (is_valid_date_to(text, *precision) && !text.starts_with("0000")) =>
        {
            match precision {
                DatePrecision::Day => "date",
                // Browsers without a month picker show a text box, held to the same form.
                DatePrecision::Month => "month",
                DatePrecision::Year => "text",
            }
        }
        Field::Datetime { .. }
            if text.is_empty()
                || (datetime.is_some()
                    && !text.starts_with("0000")
                    && text
                        .split_once('.')
                        .is_none_or(|(_, fraction)| fraction.len() <= 3)) =>
        {
            "datetime-local"
        }
        _ => "text",
    };
    let mut attributes = String::new();
    match field {
        Field::Slug {
            max_length, uses, ..
        } => {
            if let Some(max) = max_length {
                let _ = write!(attributes, " maxlength='{max}'");
            }
            if let Some(source) = uses {
                let _ = write!(attributes, " data-slug-source='{}'", escape_html(source));
            }
        }
        Field::Integer { min, max, .. } if input_type == "number" => {
            attributes.push_str(" step='1'");
            if let Some(min) = min {
                let _ = write!(attributes, " min='{min}'");
            }
            if let Some(max) = max {
                let _ = write!(attributes, " max='{max}'");
            }
        }
        Field::Number { min, max, .. } if input_type == "number" => {
            attributes.push_str(" step='any'");
            if let Some(min) = min {
                let _ = write!(attributes, " min='{min}'");
            }
            if let Some(max) = max {
                let _ = write!(attributes, " max='{max}'");
            }
        }
        Field::Date {
            precision: DatePrecision::Month,
            ..
        } => attributes.push_str(" pattern='\\d{4}-(0[1-9]|1[0-2])' placeholder='YYYY-MM'"),
        Field::Date {
            precision: DatePrecision::Year,
            ..
        } => attributes.push_str(" inputmode='numeric' pattern='\\d{4}' maxlength='4'"),
        Field::Datetime { .. } if input_type == "datetime-local" => {
            attributes.push_str(" step='1'");
        }
        // Text inputs preserve the spelling submitted to shared validation.
        Field::Email { .. } => attributes.push_str(" inputmode='email' autocomplete='email'"),
        Field::Url { .. } => attributes.push_str(" inputmode='url' autocomplete='url'"),
        _ => {}
    }
    if let Some(hint) = hint.filter(|_| matches!(input_type, "number" | "text")) {
        let _ = write!(attributes, " placeholder='{}'", escape_html(hint));
    }
    let input = format!(
        "<input type='{input_type}' id='{input_name}' name='{input_name}' value='{}'{attributes}{feedback}>",
        escape_html(text)
    );
    if let Field::Slug {
        uses: Some(source), ..
    } = field
    {
        // The script reveals the button once it has found the source field.
        let _ = write!(
            page,
            "<span class='slug-input'>{input}{}</span>",
            action(
                ButtonVariant::Secondary,
                &format!("Generate from {}", source.replace('_', " ")),
                None,
                false,
                "",
                " data-slug-generate hidden"
            ),
        );
    } else {
        page.push_str(&input);
    }
}

pub(super) fn field_label(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    escape_html(&format!("{}{}", first.to_uppercase(), chars.as_str()))
}

pub(super) fn display_timestamp(value: &str) -> String {
    let Ok(seconds) = value.parse::<i64>() else {
        return value.to_string();
    };
    let (year, month, day, hour, minute, _) = schema::value::utc_from_unix(seconds);
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .get(month.saturating_sub(1) as usize)
    .unwrap_or(&"");
    format!("{day:02} {month} {year} · {hour:02}:{minute:02} UTC")
}

pub(super) fn render_collection_editor(
    page: &mut String,
    control: &EditorField<'_>,
    fields: &FieldMap,
    limit: usize,
    current: Option<&Value>,
    // `display: table` lays the same items out as grid rows.
    grid: bool,
) {
    let items = current.and_then(Value::as_array);
    let count = items.map_or(0, Vec::len);
    let grid_style = grid.then(|| format!(" style='--grid-columns: {}'", fields.len()));
    begin_ordered_editor(page, control, Some(limit), count, grid_style.as_deref());
    if grid {
        // Each cell keeps its own label for assistive technology; the
        // header row is visual only.
        page.push_str("<div class='collection-table-head' aria-hidden='true'>");
        for (name, field) in fields {
            let _ = write!(page, "<span>{}</span>", display_label(name, field));
        }
        page.push_str("<span></span></div>");
    }
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            render_collection_item(
                page,
                control.name,
                fields,
                &index.to_string(),
                Some(item),
                control.errors,
            );
        }
    }
    page.push_str("</ol><template>");
    render_collection_item(page, control.name, fields, "__INDEX__", None, &[]);
    page.push_str("</template>");
    end_ordered_editor(page, control, count >= limit, "Add item");
}

pub(super) fn render_block_editor(
    page: &mut String,
    control: &EditorField<'_>,
    blocks: &BlockVariants,
    limit: usize,
    current: Option<&Value>,
) {
    let items = current.and_then(Value::as_array);
    let count = items.map_or(0, Vec::len);
    begin_ordered_editor(page, control, Some(limit), count, None);
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            let key = item.get("type").and_then(Value::as_str).unwrap_or_default();
            render_block_item(
                page,
                control.name,
                &index.to_string(),
                key,
                blocks.get(key),
                Some(item),
                control.errors,
            );
        }
    }
    page.push_str("</ol><label class='field'><span class='field-label'>Block type</span><select data-block-picker>");
    for key in blocks.keys() {
        let _ = write!(
            page,
            "<option value='{}'>{}</option>",
            escape_html(key),
            field_label(key)
        );
    }
    page.push_str("</select></label>");
    for (key, variant) in blocks {
        let _ = write!(
            page,
            "<template data-block-template='{}'>",
            escape_html(key)
        );
        render_block_item(
            page,
            control.name,
            "__INDEX__",
            key,
            Some(variant),
            None,
            &[],
        );
        page.push_str("</template>");
    }
    end_ordered_editor(page, control, count >= limit, "Add block");
}

pub(super) fn render_relation_editor(
    page: &mut String,
    control: &EditorField<'_>,
    source: ReferenceSource<'_>,
    required: bool,
    current: Option<&Value>,
) {
    let items = current.and_then(Value::as_array);
    begin_ordered_editor(page, control, None, items.map_or(0, Vec::len), None);
    page.push_str("<ol class='collection-list' data-collection-items>");
    if let Some(items) = items {
        for (index, item) in items.iter().enumerate() {
            render_relation_item(
                page,
                control.name,
                &index.to_string(),
                source,
                item.as_str().unwrap_or_default(),
                control.errors,
            );
        }
    }
    let state = match current {
        Some(Value::Null) => "null",
        Some(Value::Array(_)) => "array",
        _ if required => "array",
        _ => "absent",
    };
    let _ = write!(page, "</ol><input type='hidden' name='{}.__relations' value='{state}' data-relation-state><template>",
        escape_html(control.name)
    );
    render_relation_item(page, control.name, "__INDEX__", source, "", &[]);
    page.push_str("</template>");
    end_ordered_editor(page, control, false, "Add reference");
}

pub(super) fn render_relation_item(
    page: &mut String,
    name: &str,
    index: &str,
    source: ReferenceSource<'_>,
    id: &str,
    errors: &[String],
) {
    let prefix = format!("{name}.{index}");
    begin_ordered_item(page, &prefix, index, "");
    render_labelled_reference(
        page,
        &format!("{prefix}.__record"),
        &prefix,
        "Record",
        source,
        id,
        errors,
    );
    page.push_str("</li>");
}

pub(super) fn render_labelled_reference(
    page: &mut String,
    name: &str,
    path: &str,
    label: &str,
    source: ReferenceSource<'_>,
    id: &str,
    errors: &[String],
) {
    let name = escape_html(name);
    let feedback = FieldFeedback::new(&name, None, field_errors(errors, path, true));
    page.push_str(&labelled_field(&name, label, "", ""));
    render_reference_input(page, &name, source, id, &feedback.attributes);
    page.push_str(&feedback.markup);
    page.push_str("</div>");
}

pub(super) fn render_reference_input(
    page: &mut String,
    escaped_name: &str,
    source: ReferenceSource<'_>,
    id: &str,
    feedback: &str,
) {
    // Without the script this stays an ID input backed by the datalist.
    let filter = source.filter_json().map_or_else(String::new, |json| {
        format!(" data-reference-filter='{}'", escape_html(&json))
    });
    let _ = write!(page, "<span class='reference-picker' data-reference-picker data-reference-type='{}'{filter}><input type='text' id='{escaped_name}' name='{escaped_name}' value='{}' list='{}' autocomplete='off' data-reference-value{feedback}></span>",
        escape_html(source.target),
        escape_html(id),
        source.datalist_id()
    );
}

pub(super) fn begin_ordered_editor(
    page: &mut String,
    control: &EditorField<'_>,
    limit: Option<usize>,
    count: usize,
    grid_style: Option<&str>,
) {
    let class = if grid_style.is_some() {
        " collection-table"
    } else {
        ""
    };
    let grid_style = grid_style.unwrap_or_default();
    let input_name = escape_html(control.name);
    let limit = limit.map_or_else(String::new, |limit| format!(" data-limit='{limit}'"));
    let _ = write!(page, "<fieldset class='collection-field{class}'{grid_style} data-collection data-field-name='{input_name}'{limit} data-next-index='{count}'{}><legend><span class='field-label'>{}</span></legend>",
        control.feedback.attributes, control.label,
    );
}

pub(super) fn end_ordered_editor(
    page: &mut String,
    control: &EditorField<'_>,
    disabled: bool,
    label: &str,
) {
    let attributes = if disabled {
        " data-collection-action='add' disabled"
    } else {
        " data-collection-action='add'"
    };
    page.push_str(&action(
        ButtonVariant::Secondary,
        label,
        Some(Icon::Plus),
        false,
        " button-small",
        attributes,
    ));
    page.push_str(&control.feedback.markup);
    page.push_str("</fieldset>");
}

pub(super) fn render_collection_item(
    page: &mut String,
    collection_name: &str,
    fields: &FieldMap,
    index: &str,
    current: Option<&Value>,
    errors: &[String],
) {
    let prefix = format!("{collection_name}.{index}");
    begin_ordered_item(page, &prefix, index, "");
    render_ordered_item_fields(page, &prefix, fields, current, errors);
    page.push_str("</li>");
}

pub(super) fn render_block_item(
    page: &mut String,
    name: &str,
    index: &str,
    key: &str,
    variant: Option<&BlockVariant>,
    item: Option<&Value>,
    errors: &[String],
) {
    let prefix = format!("{name}.{index}");
    let label = if variant.is_some() {
        field_label(key)
    } else {
        "Unknown block".to_string()
    };
    begin_ordered_item(page, &prefix, index, &format!(" · {label}"));
    let _ = write!(
        page,
        "<input type='hidden' name='{}.__type' value='{}'>",
        escape_html(&prefix),
        escape_html(key)
    );
    match variant {
        Some(BlockVariant::Inline { fields }) => {
            let data = item.and_then(|item| item.get("data"));
            render_ordered_item_fields(page, &format!("{prefix}.data"), fields, data, errors);
        }
        Some(BlockVariant::Reference { component }) => {
            let id = item
                .and_then(|item| item.get("ref"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = format!("{prefix}.ref");
            render_labelled_reference(
                page,
                &name,
                &name,
                "Component",
                ReferenceSource::plain(component),
                id,
                errors,
            );
        }
        None => {}
    }
    page.push_str("</li>");
}

pub(super) fn begin_ordered_item(page: &mut String, prefix: &str, index: &str, label_suffix: &str) {
    let escaped_prefix = escape_html(prefix);
    let item_label = index.parse::<usize>().map_or_else(
        |_| "New item".to_string(),
        |index| format!("Item {}", index + 1),
    );
    let _ = write!(page, "<li class='collection-item' data-collection-item data-collection-index='{index}'><div class='collection-item-header'><strong><span data-collection-label>{item_label}</span>{label_suffix}</strong><div class='collection-controls'>{}{}{}</div></div><input type='hidden' name='{escaped_prefix}.__present' value='true'>",
        icon_action(Icon::ArrowUp, "Move item up", "", " data-collection-action='up'"),
        icon_action(Icon::ArrowDown, "Move item down", "", " data-collection-action='down'"),
        icon_action(Icon::Trash, "Remove item", " collection-remove", " data-collection-action='remove'"),
    );
}

pub(super) fn render_ordered_item_fields(
    page: &mut String,
    prefix: &str,
    fields: &FieldMap,
    current: Option<&Value>,
    errors: &[String],
) {
    for (name, field) in fields {
        let value = current.and_then(|object| object.get(name));
        let label = display_label(name, field);
        let input = format!("{prefix}.{name}");
        let control = EditorField::new(&input, &label, field, errors);
        render_field_with_fallback(page, &control, field, value, None);
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) fn render_field_with_fallback(
    page: &mut String,
    control: &EditorField<'_>,
    field: &Field,
    current: Option<&Value>,
    derived: Option<&Value>,
) {
    let label = control.label;
    let feedback = &control.feedback.attributes;
    let inherits = field.fallback().is_some();
    let current = current.filter(|value| !inherits || !schema::fallback::is_blank(value));
    let hint = derived.map(|value| match (field, value) {
        (Field::Select { options, .. }, Value::String(key)) => {
            options.get(key).unwrap_or(key).clone()
        }
        (_, Value::String(text)) => text.clone(),
        (_, value) => value.to_string(),
    });
    if let Field::Relation {
        to,
        multiple: true,
        required,
        filter,
        ..
    } = field
    {
        render_relation_editor(
            page,
            control,
            ReferenceSource::from_relation(to, filter),
            *required,
            current,
        );
        return;
    }
    let input_name = escape_html(control.name);
    if let Field::Richtext { records, .. } = field {
        render_rich_text_editor(page, control, field.is_required(), current, None, records);
        return;
    }
    if let Field::Menu(menu) = field {
        render_menu_editor(page, control, menu, current);
        return;
    }
    if matches!(field, Field::Video { .. }) {
        render_video_editor(page, control, field.is_required(), current);
        return;
    }
    if let Field::Json(json) = field {
        let pretty = current
            .and_then(|val| serde_json::to_string_pretty(val).ok())
            .unwrap_or_default();
        if json.write == schema::JsonWritePolicy::Api {
            let display = if pretty.is_empty() {
                String::from(
                    "<p class='field-note'>Managed by API integrations (no stored value).</p>",
                )
            } else {
                format!("<pre class='ui-code'>{}</pre>", escape_html(&pretty))
            };
            let _ = write!(page, "<div class='field'><span class='field-label'>{} <span class='badge'>API-managed</span></span>{display}</div>",
                escape_html(control.label),
            );
        } else {
            let _ = write!(page, "<label class='field'><span class='field-label'>{}</span><textarea class='ui-input' name='{}' rows='6'{}>{}</textarea></label>",
                escape_html(control.label),
                escape_html(control.name),
                if json.required { " required" } else { "" },
                escape_html(&pretty),
            );
        }
        return;
    }
    if matches!(field, Field::Location { .. }) {
        let lat = current
            .and_then(|v| v.get("lat"))
            .and_then(Value::as_f64)
            .map_or_default(|n| n.to_string());
        let lng = current
            .and_then(|v| v.get("lng"))
            .and_then(Value::as_f64)
            .map_or_default(|n| n.to_string());
        let label = current
            .and_then(|v| v.get("label"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let address = current
            .and_then(|v| v.get("address"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let map_url = current
            .and_then(|v| v.get("map_url"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = escape_html(control.name);
        let req = if field.is_required() { " required" } else { "" };
        let _ = write!(page, "<fieldset class='ui-box ui-stack u-gap-small' data-location-field='{name}'><legend class='field-label'>{}</legend>\
            <div class='location-field__search'>\
            <input class='ui-input' type='search' placeholder='Search address or place…' aria-label='Search place via Photon' data-location-query>\
            <button type='button' class='button button-secondary' data-location-search>Search address</button>\
            <button type='button' class='button button-secondary' data-location-reverse>Reverse geocode</button>\
            </div>\
            <p class='field-note' data-location-status aria-live='polite'></p>\
            <div class='location-field__results' data-location-results></div>\
            <div class='location-field__coords'>\
            <label class='field'><span class='field-label'>Latitude</span><input class='ui-input' type='number' step='any' min='-90' max='90' name='{name}.lat' value='{}' data-location-lat{req}></label>\
            <label class='field'><span class='field-label'>Longitude</span><input class='ui-input' type='number' step='any' min='-180' max='180' name='{name}.lng' value='{}' data-location-lng{req}></label>\
            </div>\
            <label class='field'><span class='field-label'>Place label</span><input class='ui-input' type='text' name='{name}.label' value='{}' data-location-label></label>\
            <label class='field'><span class='field-label'>Address</span><input class='ui-input' type='text' name='{name}.address' value='{}' data-location-address></label>\
            <label class='field'><span class='field-label'>Map link (OpenStreetMap, Google Maps or Apple Maps)</span><input class='ui-input' type='url' name='{name}.map_url' value='{}' placeholder='https://www.openstreetmap.org/...' data-location-map-url></label>\
            </fieldset>",
            escape_html(control.label),
            escape_html(&lat),
            escape_html(&lng),
            escape_html(label),
            escape_html(address),
            escape_html(map_url),
        );
        return;
    }
    if let Field::Table(table) = field {
        render_rich_text_editor(page, control, table.required, current, Some(table), &[]);
        return;
    }
    if let Field::Select {
        multiple: true,
        options,
        default,
        required,
        limit,
        ..
    } = field
    {
        render_multiple_select(
            page,
            control,
            current.or(default.as_ref()),
            options,
            *required,
            limit.unwrap_or(MAX_SELECT_ITEMS),
        );
        return;
    }
    let required = if field.is_required() && !inherits {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let classes = if matches!(field, Field::Boolean { .. }) && !inherits {
        " field-boolean"
    } else {
        ""
    };
    let timezone = match field {
        Field::Datetime { timezone, .. } => format!(
            " <small class='field-note'>({})</small>",
            escape_html(timezone.as_deref().unwrap_or("UTC"))
        ),
        _ => String::new(),
    };
    page.push_str(&labelled_field(
        &input_name,
        &format!("{label}{required}{timezone}"),
        classes,
        "",
    ));
    match field {
        Field::Textarea {
            default,
            max_length,
            ..
        } => {
            let text = current
                .and_then(Value::as_str)
                .or(default.as_deref().filter(|_| !inherits))
                .unwrap_or_default();
            let max_length = max_length.map_or_default(|max| format!(" maxlength='{max}'"));
            let placeholder = hint
                .as_ref()
                .map_or_default(|hint| format!(" placeholder='{}'", escape_html(hint)));
            let _ = write!(page, "<textarea id='{input_name}' name='{input_name}'{max_length}{placeholder}{feedback}>{}</textarea>",
                escape_html(text)
            );
        }
        Field::Select {
            options,
            default,
            required,
            ..
        } => {
            render_select_input(
                page,
                control,
                current,
                options,
                default
                    .as_ref()
                    .filter(|_| !inherits)
                    .and_then(Value::as_str),
                *required && !inherits,
                if inherits {
                    "Use fallback"
                } else {
                    "Choose an option"
                },
            );
        }
        Field::Boolean { .. } if inherits => {
            let _ = write!(page, "<select id='{input_name}' name='{input_name}'{feedback}><option value=''>Use fallback</option>"
            );
            for (value, label) in [(true, "Yes"), (false, "No")] {
                let _ = write!(
                    page,
                    "<option value='{value}'{}>{label}</option>",
                    if current.and_then(Value::as_bool) == Some(value) {
                        " selected"
                    } else {
                        ""
                    },
                );
            }
            page.push_str("</select>");
        }
        Field::Boolean { default, .. } => {
            let checked = current
                .and_then(Value::as_bool)
                .or(*default)
                .unwrap_or(false);
            let _ = write!(page, "<input type='hidden' name='{input_name}_present' value='true'><input type='checkbox' id='{input_name}' name='{input_name}' value='true'{}{feedback}>",
                if checked { " checked" } else { "" }
            );
        }
        Field::Set { .. } => {
            let text = current.map_or_default(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            });
            let _ = write!(page, "<textarea class='code-input' id='{input_name}' name='{input_name}'{feedback}>{}</textarea>",
                escape_html(&text)
            );
        }
        Field::Relation { to, filter, .. } => {
            let id = current.and_then(Value::as_str).unwrap_or_default();
            render_reference_input(
                page,
                &input_name,
                ReferenceSource::from_relation(to, filter),
                id,
                feedback,
            );
        }
        Field::Collection { .. } | Field::Block { .. } => {
            page.push_str("Nested repeatable fields are not supported.");
        }
        _ => render_scalar_input(page, &input_name, field, current, hint.as_deref(), feedback),
    }
    if let Some(hint) = hint.filter(|_| {
        matches!(
            field,
            Field::Boolean { .. }
                | Field::Select { .. }
                | Field::Date { .. }
                | Field::Datetime { .. },
        )
    }) {
        let _ = write!(
            page,
            "<small class='field-note fallback-hint'>Fallback: {}</small>",
            escape_html(&hint)
        );
    }
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

/// A video field (ADR 0056). The textarea holds the stored JSON or a bare
/// link and stays the editable fallback without scripts; `admin.js` adds the
/// link input, preview card and caption.
pub(super) fn render_video_editor(
    page: &mut String,
    control: &EditorField<'_>,
    required: bool,
    current: Option<&Value>,
) {
    let name = escape_html(control.name);
    let label = control.label;
    let required = if required {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let text = match current {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(link)) => link.clone(),
        Some(value) => value.to_string(),
    };
    let id = format!("{name}-video");
    page.push_str(&labelled_field(
        &id,
        &format!("{label}{required}"),
        " video-field",
        " data-video-field",
    ));
    let _ = write!(page, "<textarea class='code-input' id='{id}' name='{name}' placeholder='https://www.youtube.com/watch?v=…'{}>{}</textarea><p class='field-note' data-video-fallback>YouTube, Vimeo or Dailymotion link.</p>",
        control.feedback.attributes, escape_html(&text)
    );
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

pub(super) const RICH_TEXT_TOOLS: &[&[(&str, &str, &str)]] = &[
    &[
        ("bold", "Bold (Ctrl+B)", "<path d='M6 12h9a4 4 0 0 1 0 8H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h7a4 4 0 0 1 0 8'/>"),
        ("italic", "Italic (Ctrl+I)", "<path d='M19 4h-9M14 20H5M15 4 9 20'/>"),
        ("link", "Link (Ctrl+K)", "<path d='M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71'/><path d='M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71'/>"),
    ],
    &[
        ("bulletList", "Bulleted list", "<path d='M3 6h.01M3 12h.01M3 18h.01M8 6h13M8 12h13M8 18h13'/>"),
        ("orderedList", "Numbered list", "<path d='M10 6h11M10 12h11M10 18h11M4 6h1v4M4 10h2M6 18H4c0-1 2-2 2-3s-1-1.5-2-1'/>"),
        ("blockquote", "Quotation", "<path d='M17 6H3M21 12H8M21 18H8M3 12v6'/>"),
        ("image", "Image from the media library", "<rect x='3' y='3' width='18' height='18' rx='2'/><circle cx='9' cy='9' r='2'/><path d='m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21'/>"),
        ("table", "Table", "<rect x='3' y='3' width='18' height='18' rx='2'/><path d='M3 9h18M3 15h18M9 3v18M15 3v18'/>"),
        ("record", "Record", "<path d='M4 4h16v16H4zM8 9h8M8 13h5'/>"),
        ("embed", "Embed a video, post or map", "<rect x='2' y='4' width='20' height='16' rx='2'/><path d='m10 9 5 3-5 3z'/>"),
    ],
    &[
        ("moveUp", "Move block up (Alt+Up)", "<path d='m5 12 7-7 7 7M12 19V5'/>"),
        ("moveDown", "Move block down (Alt+Down)", "<path d='M12 5v14M19 12l-7 7-7-7'/>"),
    ],
    &[
        ("undo", "Undo (Ctrl+Z)", "<path d='M3 7v6h6'/><path d='M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13'/>"),
        ("redo", "Redo (Ctrl+Shift+Z)", "<path d='M21 7v6h-6'/><path d='M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3l3 2.7'/>"),
    ],
];

pub(super) const RICH_TEXT_ASSET: &str =
    "<script type='module' src='/admin/assets/richtext.js?v=11'></script>";

/// A menu: a tree of items and a form for the selected one (ADR 0104). `admin.js` fills both;
/// without it the stored value stays editable as JSON.
fn render_menu_editor(
    page: &mut String,
    control: &EditorField<'_>,
    menu: &schema::menu::MenuField,
    current: Option<&Value>,
) {
    let name = escape_html(control.name);
    let label = control.label;
    let feedback = &control.feedback.attributes;
    let required = if menu.required {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let broken: Value = control
        .errors
        .iter()
        .filter_map(|error| Some(editor_field_error(error)?.0))
        .filter(|path| {
            path.strip_prefix(control.name)
                .is_some_and(|rest| rest.starts_with('['))
        })
        .collect();
    let _ = write!(
        page,
        "<div class='field'><span class='field-label' id='{name}-label'>{label}{required}</span><div class='menu-editor' data-menu-editor data-menu-name='{name}' data-menu-depth='{}' data-menu-errors='{}' role='group' aria-labelledby='{name}-label'{feedback}><div class='menu-editor__ui' data-menu-ui hidden><div class='ui-cluster u-gap-small'>",
        menu.max_depth,
        escape_html(&broken.to_string()),
    );
    let button = |label: &str, attributes: &str| {
        action(
            ButtonVariant::Secondary,
            label,
            None,
            false,
            " button-small",
            attributes,
        )
    };
    page.push_str(&button("Add item", " data-menu-action='add'"));
    page.push_str("<label class='menu-editor__preview' data-menu-preview hidden><span>Preview in</span><select class='ui-input'><option value=''>All languages</option></select></label></div><div class='menu-editor__columns'><div data-menu-tree></div><div class='ui-box ui-stack u-gap-small' data-menu-form role='group' aria-label='Selected item' hidden><div class='ui-cluster u-gap-small'>");
    for (label, name) in [
        ("Move up", "up"),
        ("Move down", "down"),
        ("Move in", "in"),
        ("Move out", "out"),
        ("Add item inside", "inside"),
        ("Remove", "remove"),
    ] {
        page.push_str(&button(label, &format!(" data-menu-action='{name}'")));
    }
    page.push_str("</div><label class='field'><span class='field-label'>Links to</span><select class='ui-input' data-menu-kind>");
    if !menu.records.is_empty() {
        page.push_str("<option value='record'>A record</option>");
    }
    page.push_str("<option value='url'>An address</option><option value='heading'>Nothing, it is a heading</option></select></label>");
    let single = if menu.records.len() == 1 {
        " hidden"
    } else {
        ""
    };
    let _ = write!(
        page,
        "<div class='field' data-menu-for='record'><label class='field-label' for='{name}-record'>Record</label><div class='menu-editor__record'><select class='ui-input' data-menu-type aria-label='Record type'{single}>"
    );
    for record_type in &menu.records {
        let record_type = escape_html(record_type);
        let _ = write!(page, "<option value='{record_type}'>{record_type}</option>");
    }
    let _ = write!(
        page,
        "</select><span data-menu-record></span></div></div><label class='field' data-menu-for='url'><span class='field-label'>Address</span><input class='ui-input' type='text' inputmode='url' maxlength='2048' placeholder='https://example.com, /path, #section, mailto: or tel:' data-menu-url></label><label class='ui-choice' data-menu-link><input type='checkbox' data-menu-new-tab> Open in a new tab</label><div class='ui-stack u-gap-small' data-menu-labels></div><div class='ui-stack u-gap-small' data-menu-languages hidden><label class='field'><span class='field-label'>Shown in</span><select class='ui-input' data-menu-scope><option value=''>All languages</option><option value='only'>Only the chosen languages</option><option value='except'>All but the chosen languages</option></select></label><div class='ui-cluster u-gap-small' role='group' aria-label='Languages' data-menu-codes></div></div></div></div><p class='field-note' role='status' data-menu-status></p></div><textarea class='ui-input' name='{name}' rows='8' aria-labelledby='{name}-label' data-menu-value>{}</textarea></div>{}</div>",
        escape_html(&current.filter(|value| !value.is_null()).map_or_default(|value| match value {
            Value::String(text) => text.clone(),
            value => value.to_string(),
        })),
        control.feedback.markup,
    );
}

/// The panel that finds a record and places it as a card (ADR 0103). `richtext.js` replaces
/// the type keys with their names and fills the results.
fn render_record_panel(page: &mut String, records: &[String]) {
    let small_action = |variant, label, attributes| {
        action(variant, label, None, false, " button-small", attributes)
    };
    page.push_str("<div class='rich-image' data-rich-record role='group' aria-label='Record' hidden><div class='rich-record__search'>");
    let hidden = if records.len() == 1 { " hidden" } else { "" };
    let _ = write!(
        page,
        "<select data-rich-record-type aria-label='Record type'{hidden}>"
    );
    for name in records {
        let name = escape_html(name);
        let _ = write!(page, "<option value='{name}'>{name}</option>");
    }
    page.push_str("</select><input class='ui-input' type='search' placeholder='Search records' aria-label='Search records' data-rich-record-search></div><div class='rich-record__results' data-rich-record-results></div><div class='rich-image__actions'>");
    for (variant, label, attributes) in [
        (
            ButtonVariant::Primary,
            "Insert record",
            " data-rich-record-apply disabled",
        ),
        (
            ButtonVariant::Secondary,
            "Remove record",
            " data-rich-record-remove hidden",
        ),
        (
            ButtonVariant::Secondary,
            "Cancel",
            " data-rich-record-cancel",
        ),
    ] {
        page.push_str(&small_action(variant, label, attributes));
    }
    page.push_str("</div></div>");
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub(super) fn render_rich_text_editor(
    page: &mut String,
    control: &EditorField<'_>,
    required: bool,
    current: Option<&Value>,
    // A `table` field edits one table with these options (ADR 0053).
    table: Option<&schema::TableField>,
    // Types whose records may be placed as cards (ADR 0103).
    records: &[String],
) {
    use std::fmt::Write as _;
    let input_name = escape_html(control.name);
    let label = control.label;
    let feedback = &control.feedback.attributes;
    let label_id = format!("{input_name}-label");
    let valid = |value: &Value| match table {
        Some(table) => schema::rich_text::validate_table(value, "", table.rules()).is_ok(),
        None => schema::rich_text::validate(value, "").is_ok(),
    };
    let invalid = if current.is_some_and(|value| !value.is_null() && !valid(value)) {
        " data-rich-invalid"
    } else {
        ""
    };
    let rules = table.map(schema::TableField::rules);
    let table_mode = rules.map_or_else(String::new, |rules| {
        let header = match rules.header {
            Some(schema::rich_text::HeaderCells::None) => "none",
            Some(schema::rich_text::HeaderCells::Column) => "column",
            Some(schema::rich_text::HeaderCells::Both) => "both",
            _ => "row",
        };
        format!(
            " data-table-field data-table-header='{header}' data-table-rows='{}' data-table-columns='{}'{}{}{}",
            rules.max_rows,
            rules.max_columns,
            if rules.links { " data-table-links" } else { "" },
            if rules.images { " data-table-images" } else { "" },
            if rules.caption { " data-table-caption" } else { "" },
        )
    });
    let record_types = if records.is_empty() {
        String::new()
    } else {
        format!(" data-rich-records='{}'", escape_html(&records.join(",")))
    };
    let tool_allowed = |command: &str| match rules {
        None => command != "record" || !records.is_empty(),
        Some(rules) => match command {
            "bold" | "italic" | "undo" | "redo" => true,
            "link" => rules.links,
            "image" => rules.images,
            _ => false,
        },
    };
    let required = if required {
        "<span class='required-mark' aria-label='required'>*</span>"
    } else {
        ""
    };
    let _ = write!(
        page,
        "<div class='field'><span class='field-label' id='{label_id}'>{label}{required}</span><div class='rich-editor' data-rich-editor role='group' aria-labelledby='{label_id}'{invalid}{table_mode}{record_types}><div class='rich-toolbar' role='toolbar' aria-label='Formatting' aria-controls='{input_name}-surface'>"
    );
    if table.is_none() {
        page.push_str("<select class='rich-style' data-rich-style aria-label='Text style'><option value='paragraph'>Paragraph</option><option value='2'>Heading 2</option><option value='3'>Heading 3</option><option value='4'>Heading 4</option></select>");
    }
    let mut separator = table.is_none();
    for group in RICH_TEXT_TOOLS {
        let group: Vec<_> = group
            .iter()
            .filter(|(command, ..)| tool_allowed(command))
            .collect();
        if group.is_empty() {
            continue;
        }
        if separator {
            page.push_str("<span class='rich-separator' aria-hidden='true'></span>");
        }
        separator = true;
        page.push_str("<span class='rich-group'>");
        for (command, title, paths) in group {
            let pressed = if matches!(*command, "undo" | "redo" | "moveUp" | "moveDown") {
                ""
            } else {
                " aria-pressed='false'"
            };
            let _ = write!(
                page,
                "<button class='rich-button' type='button' data-rich-command='{command}' title='{title}' aria-label='{title}'{pressed}><svg class='icon' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='2' stroke-linecap='round' stroke-linejoin='round' aria-hidden='true'>{paths}</svg></button>"
            );
        }
        page.push_str("</span>");
    }
    let small_action = |variant, label, attributes| {
        action(variant, label, None, false, " button-small", attributes)
    };
    page.push_str("</div><div class='rich-link' data-rich-link hidden><input type='text' inputmode='url' placeholder='https://example.com, /path or #section' aria-label='Link address' data-rich-link-input>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Apply",
        " data-rich-link-apply",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove",
        " data-rich-link-remove",
    ));
    page.push_str("</div><div class='rich-image' data-rich-image role='group' aria-label='Image' hidden><div class='ui-cluster u-gap-small'><input class='ui-input' type='search' placeholder='Search images' aria-label='Search images' data-rich-image-search>");
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Upload image",
        " data-rich-image-upload",
    ));
    page.push_str("</div><div class='rich-image__results' data-rich-image-results></div><div class='rich-image__text'><label><span>Alternative text</span><input type='text' maxlength='1000' data-rich-image-alt placeholder='Leave empty to use the media item&#x27;s alternative text'></label><label><span>Caption</span><input type='text' maxlength='500' data-rich-image-caption></label></div><div class='rich-image__actions'>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Insert image",
        " data-rich-image-apply disabled",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove image",
        " data-rich-image-remove hidden",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Cancel",
        " data-rich-image-cancel",
    ));
    page.push_str("</div></div><div class='rich-image' data-rich-embed role='group' aria-label='Embed' hidden><input type='url' placeholder='YouTube, Vimeo, X, Bluesky, Google Maps or OpenStreetMap link' aria-label='Embed link' data-rich-embed-url><p class='field-note video-field__status' data-rich-embed-status aria-live='polite'></p><div class='video-card' data-rich-embed-preview hidden></div><div class='rich-image__text'><label><span>Caption</span><input type='text' maxlength='500' data-rich-embed-caption></label></div><div class='rich-image__actions'>");
    page.push_str(&small_action(
        ButtonVariant::Primary,
        "Insert embed",
        " data-rich-embed-apply disabled",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Remove embed",
        " data-rich-embed-remove hidden",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Cancel",
        " data-rich-embed-cancel",
    ));
    page.push_str("</div></div>");
    if !records.is_empty() {
        render_record_panel(page, records);
    }
    page.push_str(
        "<div class='rich-table' data-rich-table role='group' aria-label='Table' hidden>",
    );
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Add row",
        " data-rich-table-command='addRowAfter'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete row",
        " data-rich-table-command='deleteRow'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Add column",
        " data-rich-table-command='addColumnAfter'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete column",
        " data-rich-table-command='deleteColumn'",
    ));
    page.push_str(&small_action(ButtonVariant::Secondary, "Merge cells", " data-rich-table-command='mergeCells' title='Select cells by dragging or with Shift and the arrow keys'"));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Split cell",
        " data-rich-table-command='splitCell'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Header row",
        " data-rich-table-command='toggleHeaderRow' aria-pressed='false'",
    ));
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Header column",
        " data-rich-table-command='toggleHeaderColumn' aria-pressed='false'",
    ));
    page.push_str("<input type='text' maxlength='500' placeholder='Caption' aria-label='Table caption' data-rich-table-caption>");
    page.push_str(&small_action(
        ButtonVariant::Secondary,
        "Delete table",
        " data-rich-table-command='deleteTable'",
    ));
    page.push_str("</div>");
    // The textarea is the no-script JSON fallback; the module hides it once mounted.
    let _ = write!(
        page,
        "<div class='rich-surface' id='{input_name}-surface' data-rich-surface></div><div class='rich-status' data-rich-status aria-live='polite'></div><textarea class='code-input' name='{input_name}' aria-labelledby='{label_id}'{feedback}>{}</textarea></div>",
        escape_html(&current.map_or_default(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned)))
    );
    page.push_str(&control.feedback.markup);
    page.push_str("</div>");
}

pub(super) fn render_multiple_select(
    page: &mut String,
    control: &EditorField<'_>,
    current: Option<&Value>,
    options: &schema::FieldOptions,
    required: bool,
    limit: usize,
) {
    let input_name = escape_html(control.name);
    let label = control.label;
    let min = usize::from(required);
    let _ = write!(page, "<fieldset class='collection-field' data-multiple-select{}><legend><span class='field-label'>{label}</span></legend><p class='field-note'>Choose {min} to {limit} options. Selected options are saved in list order.</p><ol class='collection-list'>",
        control.feedback.attributes
    );

    let mut ordered = Vec::with_capacity(options.len());
    let mut seen = HashSet::new();
    if let Some(values) = current.and_then(Value::as_array) {
        for key in values.iter().filter_map(Value::as_str) {
            if let Some((key, label)) = options.get_key_value(key) {
                if seen.insert(key) {
                    ordered.push((key, label));
                }
            }
        }
    }
    let selected_count = ordered.len();
    ordered.extend(options.iter().filter(|(key, _)| !seen.contains(key)));
    for (index, (key, label)) in ordered.into_iter().enumerate() {
        let checked = if index < selected_count {
            " checked"
        } else {
            ""
        };
        let _ = write!(page, "<li class='collection-item-header'><label class='ui-choice'><input type='checkbox' name='{input_name}.__choice.{index}' value='{}'{checked}> {}</label><div class='collection-controls' data-choice-controls>{}{}</div></li>",
            escape_html(key), escape_html(label),
            icon_action(Icon::ArrowUp, &format!("Move {label} up"), "", " data-choice-move='up'"),
            icon_action(Icon::ArrowDown, &format!("Move {label} down"), "", " data-choice-move='down'"),
        );
    }
    let _ = write!(
        page,
        "</ol><input type='hidden' name='{input_name}.__choices' value='true'>{}</fieldset>",
        control.feedback.markup,
    );
}

pub(super) fn render_select_input(
    page: &mut String,
    control: &EditorField<'_>,
    current: Option<&Value>,
    options: &schema::FieldOptions,
    default: Option<&str>,
    required: bool,
    empty_label: &str,
) {
    let input_name = escape_html(control.name);
    let feedback = &control.feedback.attributes;
    let selected = current
        .and_then(Value::as_str)
        .or(default)
        .unwrap_or_default();
    let _ = write!(
        page,
        "<select id='{input_name}' name='{input_name}'{feedback}{}>",
        if required { " required" } else { "" }
    );
    let _ = write!(
        page,
        "<option value=''{}{}>{empty_label}</option>",
        if selected.is_empty() { " selected" } else { "" },
        if required { " disabled hidden" } else { "" }
    );
    for (option_value, label) in options {
        let value = escape_html(option_value);
        let _ = write!(
            page,
            "<option value='{value}'{}>{}</option>",
            if option_value == selected {
                " selected"
            } else {
                ""
            },
            escape_html(label)
        );
    }
    page.push_str("</select>");
}
