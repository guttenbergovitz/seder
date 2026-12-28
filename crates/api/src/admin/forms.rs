use super::{editable_type, seo};
use schema::{
    value::{datetime_from_input, datetime_from_zone_input},
    BlockVariant, BlockVariants, Field, FieldMap, Registry, MEDIA_FILE_FIELDS, MEDIA_TYPE,
};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};

pub(super) fn record_data(
    registry: &Registry,
    record_type: &str,
    fields: &HashMap<String, String>,
) -> (Value, Vec<String>) {
    let Some(definition) = editable_type(registry, record_type) else {
        return (
            Value::Object(Map::new()),
            vec!["Unknown collection".to_string()],
        );
    };
    let mut data = Map::new();
    let mut errors = Vec::new();
    for (name, field) in &definition.fields {
        if record_type == MEDIA_TYPE && MEDIA_FILE_FIELDS.contains(&name.as_str()) {
            // The service keeps the uploaded file facts.
            continue;
        }
        if field
            .admin()
            .is_some_and(schema::FieldAdmin::keeps_stored_value)
        {
            // Hidden and read-only fields are never submitted (ADR 0054).
            continue;
        }
        match field {
            Field::Collection { fields: nested, .. } => {
                let items = parse_collection_input(name, nested, fields, &mut errors);
                data.insert(name.clone(), Value::Array(items));
                continue;
            }
            Field::Relation { multiple: true, .. } => {
                if let Some(value) = parse_relation_form(name, name, field, fields, &mut errors) {
                    data.insert(name.clone(), value);
                }
                continue;
            }
            Field::Block { blocks, .. } => {
                let items = parse_block_input(name, blocks, fields, &mut errors);
                data.insert(name.clone(), Value::Array(items));
                continue;
            }
            Field::Location { .. } => {
                if let Some(loc) = parse_location_fields(name, fields, &mut errors) {
                    data.insert(name.clone(), loc);
                }
                continue;
            }
            _ => {}
        }
        if let Field::Select { multiple: true, .. } = field {
            if let Some(value) = parse_multiple_select(name, fields) {
                data.insert(name.clone(), value);
            }
            continue;
        }
        if matches!(field, Field::Boolean { .. }) && field.fallback().is_none() {
            let present = fields.contains_key(&format!("{name}_present"));
            if present || fields.contains_key(name) {
                let checked = fields
                    .get(name)
                    .is_some_and(|value| value == "true" || value == "on");
                data.insert(name.clone(), Value::Bool(checked));
            }
            continue;
        }
        let Some(value) = fields.get(name) else {
            continue;
        };
        let parsed = parse_field_input(name, field, value, &mut errors);
        if let Some(value) = parsed {
            data.insert(name.clone(), value);
        }
    }
    if definition.seo_preset().is_some() {
        let overrides = seo::form_values(fields);
        if !overrides.is_empty() {
            data.insert("seo".to_string(), Value::Object(overrides));
        }
    }
    (Value::Object(data), errors)
}

pub(super) fn ordered_item_indices(
    name: &str,
    fields: &HashMap<String, String>,
) -> BTreeSet<usize> {
    let prefix = format!("{name}.");
    fields
        .keys()
        .filter_map(|key| {
            let suffix = key.strip_prefix(&prefix)?;
            let (index, marker) = suffix.split_once('.')?;
            (marker == "__present")
                .then(|| index.parse::<usize>().ok())
                .flatten()
        })
        .collect()
}

pub(super) fn parse_collection_input(
    name: &str,
    definition: &FieldMap,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    ordered_item_indices(name, fields)
        .into_iter()
        .enumerate()
        .map(|(position, index)| {
            let prefix = format!("{name}.{index}");
            parse_ordered_item(
                &prefix,
                &format!("{name}[{position}]"),
                definition,
                fields,
                errors,
            )
        })
        .collect()
}

pub(super) fn parse_block_input(
    name: &str,
    blocks: &BlockVariants,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    ordered_item_indices(name, fields)
        .into_iter()
        .enumerate()
        .map(|(position, index)| {
            let prefix = format!("{name}.{index}");
            let key = fields.get(&format!("{prefix}.__type")).map(String::as_str);
            let path = format!("{name}[{position}]");
            let reference = fields.get(&format!("{prefix}.ref"));
            let data_prefix = format!("{prefix}.data");
            let data_fields_prefix = format!("{data_prefix}.");
            match key.and_then(|key| blocks.get(key)) {
                Some(BlockVariant::Inline { fields: definition }) => {
                    if reference.is_some() {
                        errors.push(format!("{path}.ref: unknown block entry key"));
                    }
                    for input in fields
                        .keys()
                        .filter_map(|input| input.strip_prefix(&data_fields_prefix))
                    {
                        if !is_block_field_input(definition, input) {
                            errors.push(format!("{path}.data.{input}: unknown field"));
                        }
                    }
                    let data = parse_ordered_item(
                        &data_prefix,
                        &format!("{path}.data"),
                        definition,
                        fields,
                        errors,
                    );
                    serde_json::json!({"type": key, "data": data})
                }
                Some(BlockVariant::Reference { .. }) => {
                    if fields
                        .keys()
                        .any(|name| name == &data_prefix || name.starts_with(&data_fields_prefix))
                    {
                        errors.push(format!("{path}.data: unknown block entry key"));
                    }
                    serde_json::json!({"type": key, "ref": reference})
                }
                None => serde_json::json!({"type": key}),
            }
        })
        .collect()
}

pub(super) fn is_block_field_input(fields: &FieldMap, input: &str) -> bool {
    if let Some(field) = fields.get(input) {
        return !matches!(field, Field::Select { multiple: true, .. });
    }
    if input
        .strip_suffix("_present")
        .is_some_and(|name| matches!(fields.get(name), Some(Field::Boolean { .. })))
    {
        return true;
    }
    let relation = input.strip_suffix(".__relations").or_else(|| {
        let (prefix, marker) = input.rsplit_once('.')?;
        if !matches!(marker, "__present" | "__record") {
            return None;
        }
        let (name, index) = prefix.rsplit_once('.')?;
        index.parse::<usize>().ok().map(|_| name)
    });
    if let Some(name) = relation {
        return matches!(
            fields.get(name),
            Some(Field::Relation { multiple: true, .. })
        );
    }
    let multiple_select = input.strip_suffix(".__choices").or_else(|| {
        let (name, index) = input.rsplit_once(".__choice.")?;
        index.parse::<usize>().ok().map(|_| name)
    });
    matches!(
        multiple_select.and_then(|name| fields.get(name)),
        Some(Field::Select { multiple: true, .. })
    )
}

pub(super) fn parse_ordered_item(
    prefix: &str,
    path: &str,
    definition: &FieldMap,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Value {
    let mut item = Map::new();
    for (name, field) in definition {
        let input = format!("{prefix}.{name}");
        let value = match field {
            Field::Select { multiple: true, .. } => parse_multiple_select(&input, fields),
            Field::Relation { multiple: true, .. } => {
                parse_relation_form(&input, &format!("{path}.{name}"), field, fields, errors)
            }
            Field::Boolean { .. } => fields.contains_key(&format!("{input}_present")).then(|| {
                Value::Bool(
                    fields
                        .get(&input)
                        .is_some_and(|value| value == "true" || value == "on"),
                )
            }),
            _ => fields.get(&input).and_then(|value| {
                parse_field_input(&format!("{path}.{name}"), field, value, errors)
            }),
        };
        if let Some(value) = value {
            item.insert(name.clone(), value);
        }
    }
    Value::Object(item)
}

pub(super) fn parse_relation_form(
    name: &str,
    path: &str,
    field: &Field,
    fields: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Option<Value> {
    let Some(state) = fields.get(&format!("{name}.__relations")) else {
        // Accept an editor form opened before the ordered control was deployed.
        return fields
            .get(name)
            .and_then(|value| parse_field_input(path, field, value, errors));
    };
    let values: Vec<_> = ordered_item_indices(name, fields)
        .into_iter()
        .filter_map(|index| fields.get(&format!("{name}.{index}.__record")))
        .filter(|id| !id.trim().is_empty())
        .map(|id| Value::from(id.as_str()))
        .collect();
    if !values.is_empty() || state == "array" {
        Some(Value::Array(values))
    } else if state == "null" {
        Some(Value::Null)
    } else {
        None
    }
}

pub(super) fn parse_multiple_select(name: &str, fields: &HashMap<String, String>) -> Option<Value> {
    let prefix = format!("{name}.__choice.");
    let mut choices: Vec<_> = fields
        .iter()
        .filter_map(|(name, value)| {
            let index = name.strip_prefix(&prefix)?.parse::<usize>().ok()?;
            Some((index, value))
        })
        .collect();
    if choices.is_empty() && !fields.contains_key(&format!("{name}.__choices")) {
        return None;
    }
    choices.sort_unstable();
    Some(Value::Array(
        choices
            .into_iter()
            .map(|(_, key)| Value::from(key.as_str()))
            .collect(),
    ))
}

#[expect(clippy::too_many_lines, reason = "one match arm per field kind")]
pub(super) fn parse_field_input(
    name: &str,
    field: &Field,
    value: &str,
    errors: &mut Vec<String>,
) -> Option<Value> {
    if field.fallback().is_some() && value.trim().is_empty() {
        return None;
    }
    match field {
        Field::Text { .. } | Field::Textarea { .. } | Field::Slug { uses: Some(_), .. } => {
            Some(Value::String(value.to_string()))
        }
        Field::Slug { .. } | Field::Date { .. } | Field::Email { .. } | Field::Url { .. } => {
            (!value.is_empty()).then(|| Value::String(value.to_string()))
        }
        Field::Datetime { timezone, .. } => {
            let datetime = match timezone {
                Some(zone) => datetime_from_zone_input(value, zone),
                None => datetime_from_input(value),
            };
            if value.is_empty() {
                None
            } else if let Some(datetime) = datetime {
                Some(Value::String(datetime))
            } else {
                errors.push(match timezone {
                    Some(zone) => format!(
                        "{name}: expected a date and time that exists in {zone}; a clock \
                         change skips some"
                    ),
                    None => format!("{name}: expected a valid UTC date and time"),
                });
                Some(Value::String(value.to_string()))
            }
        }
        Field::Number { .. } => {
            if value.is_empty() {
                None
            } else if let Some(number) = value
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
            {
                Some(Value::Number(number))
            } else {
                errors.push(format!("{name}: expected a finite number"));
                Some(Value::String(value.to_string()))
            }
        }
        Field::Select { .. } => (!value.is_empty()).then(|| Value::String(value.to_string())),
        Field::Integer { .. } => match value.parse::<i64>() {
            Ok(number) => Some(Value::from(number)),
            Err(_) if value.is_empty() => None,
            Err(_) => {
                errors.push(format!("{name}: expected an integer"));
                Some(Value::String(value.to_string()))
            }
        },
        Field::Boolean { .. } => Some(Value::Bool(value == "true" || value == "on")),
        Field::Video { .. } => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else if value.starts_with('{') {
                if let Ok(value) = serde_json::from_str::<Value>(value) {
                    Some(value)
                } else {
                    errors.push(format!("{name}: expected a video link"));
                    Some(Value::String(value.to_string()))
                }
            } else {
                // A bare link; the service turns it into a video value.
                Some(Value::String(value.to_string()))
            }
        }
        Field::Json(json) => {
            if json.write == schema::JsonWritePolicy::Api {
                None
            } else {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    None
                } else if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    Some(parsed)
                } else {
                    errors.push(format!("{name}: expected valid JSON"));
                    Some(Value::String(value.to_string()))
                }
            }
        }
        Field::Location { .. } => None,
        Field::Set { .. }
        | Field::Richtext { .. }
        | Field::Table(_)
        | Field::Menu(_)
        | Field::Relation { multiple: true, .. }
            if value.is_empty() =>
        {
            None
        }
        Field::Set { .. }
        | Field::Richtext { .. }
        | Field::Table(_)
        | Field::Menu(_)
        | Field::Relation { multiple: true, .. } => {
            if let Ok(value) = serde_json::from_str::<Value>(value) {
                Some(value)
            } else {
                errors.push(format!("{name}: expected valid JSON"));
                Some(Value::String(value.to_string()))
            }
        }
        Field::Relation {
            multiple: false, ..
        } => (!value.trim().is_empty()).then(|| Value::String(value.to_string())),
        // The editor registry turns these into relations before parsing.
        Field::File(_) | Field::Image(_) => {
            (!value.trim().is_empty()).then(|| Value::String(value.to_string()))
        }
        Field::Collection { .. } | Field::Block { .. } => {
            errors.push(format!(
                "{name}: nested repeatable fields are not supported"
            ));
            None
        }
    }
}

fn parse_location_fields(
    name: &str,
    form: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Option<Value> {
    let lat_raw = form
        .get(&format!("{name}.lat"))
        .map_or_default(|s| s.trim());
    let lng_raw = form
        .get(&format!("{name}.lng"))
        .map_or_default(|s| s.trim());
    let label = form
        .get(&format!("{name}.label"))
        .map_or_default(|s| s.trim());
    let address = form
        .get(&format!("{name}.address"))
        .map_or_default(|s| s.trim());
    let map_url = form
        .get(&format!("{name}.map_url"))
        .map_or_default(|s| s.trim());

    if lat_raw.is_empty()
        && lng_raw.is_empty()
        && label.is_empty()
        && address.is_empty()
        && map_url.is_empty()
    {
        return None;
    }

    let mut obj = Map::new();
    match lat_raw.parse::<f64>() {
        Ok(lat) if lat.is_finite() => {
            if let Some(num) = serde_json::Number::from_f64(lat) {
                obj.insert("lat".to_owned(), Value::Number(num));
            }
        }
        _ => errors.push(format!("{name}.lat: expected a valid latitude")),
    }
    match lng_raw.parse::<f64>() {
        Ok(lng) if lng.is_finite() => {
            if let Some(num) = serde_json::Number::from_f64(lng) {
                obj.insert("lng".to_owned(), Value::Number(num));
            }
        }
        _ => errors.push(format!("{name}.lng: expected a valid longitude")),
    }
    if !label.is_empty() {
        obj.insert("label".to_owned(), Value::String(label.to_owned()));
    }
    if !address.is_empty() {
        obj.insert("address".to_owned(), Value::String(address.to_owned()));
    }
    if !map_url.is_empty() {
        obj.insert("map_url".to_owned(), Value::String(map_url.to_owned()));
    }
    Some(Value::Object(obj))
}
