//! OpenAPI 3.1 specification and strict TypeScript type codegen from `Registry` (ADR 0082).

use schema::{BlockVariant, Field, FieldMap, JsonShape, RecordType, Registry};
use serde_json::{json, Map, Value};
use std::fmt::Write as _;

/// Converts a snake_case or kebab-case identifier to PascalCase (e.g. `blog_posts` -> `BlogPosts`).
fn pascal_case(raw: &str) -> String {
    let mut out = String::new();
    for segment in raw.split(|c: char| !c.is_ascii_alphanumeric()) {
        if segment.is_empty() {
            continue;
        }
        let mut chars = segment.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("Type{out}")
    } else {
        out
    }
}

fn is_field_required(field: &Field) -> bool {
    match field {
        Field::Text { required, .. }
        | Field::Textarea { required, .. }
        | Field::Richtext { required, .. }
        | Field::Slug { required, .. }
        | Field::Date { required, .. }
        | Field::Datetime { required, .. }
        | Field::Email { required, .. }
        | Field::Url { required, .. }
        | Field::Number { required, .. }
        | Field::Select { required, .. }
        | Field::Integer { required, .. }
        | Field::Boolean { required, .. }
        | Field::Set { required, .. }
        | Field::Collection { required, .. }
        | Field::Block { required, .. }
        | Field::Relation { required, .. }
        | Field::Video { required, .. }
        | Field::Location { required, .. } => *required,
        Field::File(asset) | Field::Image(asset) => asset.required,
        Field::Table(table) => table.required,
        Field::Json(json_field) => json_field.required,
    }
}

fn field_to_openapi(field: &Field, registry: &Registry) -> Value {
    match field {
        Field::Text { max_length, .. }
        | Field::Textarea { max_length, .. }
        | Field::Slug { max_length, .. } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("string"));
            if let Some(max) = max_length {
                obj.insert("maxLength".into(), json!(max));
            }
            Value::Object(obj)
        }
        Field::Date { .. } => json!({ "type": "string", "format": "date" }),
        Field::Datetime { .. } => json!({ "type": "string", "format": "date-time" }),
        Field::Email { .. } => json!({ "type": "string", "format": "email" }),
        Field::Url { .. } => json!({ "type": "string", "format": "uri" }),
        Field::Number { min, max, .. } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("number"));
            if let Some(v) = min {
                obj.insert("minimum".into(), json!(v));
            }
            if let Some(v) = max {
                obj.insert("maximum".into(), json!(v));
            }
            Value::Object(obj)
        }
        Field::Integer { min, max, .. } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("integer"));
            if let Some(v) = min {
                obj.insert("minimum".into(), json!(v));
            }
            if let Some(v) = max {
                obj.insert("maximum".into(), json!(v));
            }
            Value::Object(obj)
        }
        Field::Boolean { .. } => json!({ "type": "boolean" }),
        Field::Select {
            options, multiple, ..
        } => {
            let values: Vec<Value> = options.keys().map(|k| json!(k)).collect();
            let item = json!({ "type": "string", "enum": values });
            if *multiple {
                json!({ "type": "array", "items": item })
            } else {
                item
            }
        }
        Field::Richtext { .. } | Field::Table(_) => {
            json!({ "$ref": "#/components/schemas/SederRichTextDoc" })
        }
        Field::Video { .. } => json!({ "$ref": "#/components/schemas/SederVideoValue" }),
        Field::Location { .. } => json!({ "$ref": "#/components/schemas/SederLocationValue" }),
        Field::File(asset) | Field::Image(asset) => {
            if asset.multiple {
                json!({ "type": "array", "items": { "type": "string" } })
            } else {
                json!({ "type": "string" })
            }
        }
        Field::Relation { multiple, .. } => {
            if *multiple {
                json!({ "type": "array", "items": { "type": "string" } })
            } else {
                json!({ "type": "string" })
            }
        }
        Field::Set { fields, .. } => fields_to_openapi_object(fields, registry),
        Field::Collection { fields, .. } => {
            json!({
                "type": "array",
                "items": fields_to_openapi_object(fields, registry),
            })
        }
        Field::Block { blocks, .. } => {
            let variants: Vec<Value> = blocks
                .iter()
                .map(|(variant_key, variant)| match variant {
                    BlockVariant::Inline { fields, .. } => {
                        let mut props = Map::new();
                        let mut req = vec![json!("type")];
                        props.insert("type".into(), json!({ "const": variant_key }));
                        for (k, f) in fields {
                            props.insert(k.clone(), field_to_openapi(f, registry));
                            if is_field_required(f) {
                                req.push(json!(k));
                            }
                        }
                        json!({
                            "type": "object",
                            "properties": props,
                            "required": req,
                        })
                    }
                    BlockVariant::Reference { component } => {
                        json!({
                            "type": "object",
                            "properties": {
                                "type": { "const": variant_key },
                                "component": { "const": component },
                                "record": { "type": "string" }
                            },
                            "required": ["type", "record"]
                        })
                    }
                })
                .collect();
            json!({ "type": "array", "items": { "oneOf": variants } })
        }
        Field::Json(json_field) => match json_field.shape {
            JsonShape::Object => json!({ "type": "object", "additionalProperties": true }),
            JsonShape::Array => json!({ "type": "array", "items": {} }),
            JsonShape::Any => json!({}),
        },
    }
}

fn fields_to_openapi_object(fields: &FieldMap, registry: &Registry) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (name, field) in fields {
        properties.insert(name.clone(), field_to_openapi(field, registry));
        if is_field_required(field) {
            required.push(json!(name));
        }
    }
    let mut obj = Map::new();
    obj.insert("type".into(), json!("object"));
    obj.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        obj.insert("required".into(), Value::Array(required));
    }
    Value::Object(obj)
}

fn record_type_data_openapi(def: &RecordType, registry: &Registry) -> Value {
    let mut schema = fields_to_openapi_object(&def.fields, registry);
    if def.seo.is_some() {
        if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            props.insert(
                "seo".into(),
                json!({ "$ref": "#/components/schemas/SederSeoValue" }),
            );
        }
    }
    schema
}

/// Generates an OpenAPI 3.1.0 specification reflecting the active `Registry`.
pub fn generate_openapi(registry: &Registry) -> Value {
    let mut schemas = Map::new();
    schemas.insert(
        "SederRichTextDoc".into(),
        json!({
            "type": "object",
            "properties": {
                "type": { "const": "doc" },
                "content": { "type": "array", "items": { "type": "object" } }
            },
            "required": ["type", "content"]
        }),
    );
    schemas.insert(
        "SederLocationValue".into(),
        json!({
            "type": "object",
            "properties": {
                "lat": { "type": "number" },
                "lng": { "type": "number" },
                "label": { "type": ["string", "null"] },
                "address": { "type": ["string", "null"] }
            },
            "required": ["lat", "lng"]
        }),
    );
    schemas.insert(
        "SederVideoValue".into(),
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string", "format": "uri" },
                "provider": { "type": ["string", "null"] },
                "title": { "type": ["string", "null"] },
                "thumbnail": { "type": ["string", "null"] }
            },
            "required": ["url"]
        }),
    );
    schemas.insert(
        "SederSeoValue".into(),
        json!({
            "type": "object",
            "properties": {
                "title": { "type": ["string", "null"] },
                "description": { "type": ["string", "null"] },
                "canonical": { "type": ["string", "null"] },
                "noindex": { "type": "boolean" },
                "nofollow": { "type": "boolean" },
                "og_title": { "type": ["string", "null"] },
                "og_description": { "type": ["string", "null"] }
            }
        }),
    );
    schemas.insert(
        "SederProblemDetails".into(),
        json!({
            "type": "object",
            "properties": {
                "type": { "type": "string" },
                "title": { "type": "string" },
                "status": { "type": "integer" },
                "detail": { "type": "string" }
            },
            "required": ["title", "status"]
        }),
    );
    schemas.insert(
        "SederRecordEnvelope".into(),
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "type": { "type": "string" },
                "data": { "type": "object" },
                "created_at": { "type": "string", "format": "date-time" },
                "updated_at": { "type": "string", "format": "date-time" },
                "locale": { "type": ["string", "null"] },
                "resolved_locale": { "type": ["string", "null"] },
                "constants": { "type": "object", "additionalProperties": true },
                "_expanded": { "type": "object", "additionalProperties": true }
            },
            "required": ["id", "type", "data", "created_at", "updated_at"]
        }),
    );

    let mut paths = Map::new();
    let expand_param = json!({
        "name": "expand",
        "in": "query",
        "description": "Comma-separated relation or media field paths to expand (max depth 2, e.g. cover,author.avatar).",
        "schema": { "type": "string" }
    });
    let locale_param = json!({
        "name": "locale",
        "in": "query",
        "description": "Requested locale code (when localisation is enabled).",
        "schema": { "type": "string" }
    });
    let format_param = json!({
        "name": "format",
        "in": "query",
        "description": "Set to 'markdown' to receive canonical Markdown with YAML frontmatter.",
        "schema": { "type": "string", "enum": ["json", "markdown"] }
    });

    for (key, def) in registry.all_types() {
        let type_name = pascal_case(key);
        let data_schema_name = format!("{type_name}Data");
        let record_schema_name = format!("{type_name}Record");
        schemas.insert(
            data_schema_name.clone(),
            record_type_data_openapi(def, registry),
        );
        schemas.insert(
            record_schema_name.clone(),
            json!({
                "allOf": [
                    { "$ref": "#/components/schemas/SederRecordEnvelope" },
                    {
                        "type": "object",
                        "properties": {
                            "type": { "const": key },
                            "data": { "$ref": format!("#/components/schemas/{data_schema_name}") }
                        }
                    }
                ]
            }),
        );

        if registry.singletons.contains_key(key) {
            paths.insert(
                format!("/api/v1/singletons/{key}"),
                json!({
                    "get": {
                        "summary": format!("Get published {} singleton", def.name),
                        "parameters": [locale_param, format_param, expand_param],
                        "responses": {
                            "200": {
                                "description": "Published singleton record",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "404": { "description": "Not Found" }
                        }
                    }
                }),
            );
        } else if !registry.components.contains_key(key) {
            paths.insert(
                format!("/api/v1/content/{key}"),
                json!({
                    "get": {
                        "summary": format!("List published {}", def.name),
                        "parameters": [
                            { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 20 } },
                            { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 } },
                            locale_param,
                            expand_param,
                        ],
                        "responses": {
                            "200": {
                                "description": "Paginated list of published records",
                                "content": {
                                    "application/json": {
                                        "schema": {
                                            "type": "object",
                                            "properties": {
                                                "items": {
                                                    "type": "array",
                                                    "items": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                                },
                                                "meta": {
                                                    "type": "object",
                                                    "properties": {
                                                        "limit": { "type": "integer" },
                                                        "offset": { "type": "integer" },
                                                        "count": { "type": "integer" },
                                                        "has_next": { "type": "boolean" }
                                                    },
                                                    "required": ["limit", "offset", "count"]
                                                }
                                            },
                                            "required": ["items", "meta"]
                                        }
                                    }
                                }
                            }
                        }
                    },
                    "post": {
                        "summary": format!("Create a draft {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "data": { "$ref": format!("#/components/schemas/{data_schema_name}") }
                                        },
                                        "required": ["data"]
                                    }
                                }
                            }
                        },
                        "responses": {
                            "201": { "description": "Draft created" },
                            "401": { "description": "Unauthorized" },
                            "422": { "description": "Validation error" }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}"),
                json!({
                    "get": {
                        "summary": format!("Get published {} by ID", def.singular_name),
                        "parameters": [
                            { "name": "id", "in": "path", "required": true, "schema": { "type": "string" } },
                            locale_param,
                            format_param,
                            expand_param,
                        ],
                        "responses": {
                            "200": {
                                "description": "Published record",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "404": { "description": "Not Found" }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/by-slug/{{slug}}"),
                json!({
                    "get": {
                        "summary": format!("Get published {} by slug", def.singular_name),
                        "parameters": [
                            { "name": "slug", "in": "path", "required": true, "schema": { "type": "string" } },
                            locale_param,
                            format_param,
                            expand_param,
                        ],
                        "responses": {
                            "200": {
                                "description": "Published record",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "404": { "description": "Not Found" }
                        }
                    }
                }),
            );
        }
    }

    for (form_key, form) in &registry.forms {
        let form_schema = format!("{}FormSubmission", pascal_case(form_key));
        schemas.insert(
            form_schema.clone(),
            fields_to_openapi_object(&form.fields, registry),
        );
        paths.insert(
            format!("/api/v1/forms/{form_key}/submissions"),
            json!({
                "post": {
                    "summary": format!("Submit '{}'", form.name),
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "data": { "$ref": format!("#/components/schemas/{form_schema}") }
                                    },
                                    "required": ["data"]
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": { "description": "Submission accepted" },
                        "422": { "description": "Validation error" },
                        "429": { "description": "Rate limited" }
                    }
                }
            }),
        );
    }

    paths.insert(
        "/api/v1/search".into(),
        json!({
            "get": {
                "summary": "Full-text search across published records",
                "parameters": [
                    { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                    { "name": "type", "in": "query", "schema": { "type": "string" } },
                    locale_param,
                    { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 20 } }
                ],
                "responses": { "200": { "description": "Search results" } }
            }
        }),
    );

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Seder CMS REST API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Generated dynamically from the loaded contenttypes.yaml schema (ADR 0082)."
        },
        "paths": paths,
        "components": {
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer"
                }
            },
            "schemas": schemas
        }
    })
}

fn ts_string_literal(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

fn field_to_ts(field: &Field, indent: usize) -> String {
    match field {
        Field::Text { .. }
        | Field::Textarea { .. }
        | Field::Slug { .. }
        | Field::Date { .. }
        | Field::Datetime { .. }
        | Field::Email { .. }
        | Field::Url { .. } => "string".to_string(),
        Field::Number { .. } | Field::Integer { .. } => "number".to_string(),
        Field::Boolean { .. } => "boolean".to_string(),
        Field::Select {
            options, multiple, ..
        } => {
            let union = if options.is_empty() {
                "string".to_string()
            } else {
                options
                    .keys()
                    .map(|k| ts_string_literal(k))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            if *multiple {
                format!("ReadonlyArray<{union}>")
            } else {
                union
            }
        }
        Field::Richtext { .. } | Field::Table(_) => "SederRichTextDoc".to_string(),
        Field::Video { .. } => "SederVideoValue".to_string(),
        Field::Location { .. } => "SederLocationValue".to_string(),
        Field::File(asset) | Field::Image(asset) => {
            if asset.multiple {
                "readonly string[]".to_string()
            } else {
                "string".to_string()
            }
        }
        Field::Relation { multiple, .. } => {
            if *multiple {
                "readonly string[]".to_string()
            } else {
                "string".to_string()
            }
        }
        Field::Set { fields, .. } => fields_to_ts_object(fields, indent),
        Field::Collection { fields, .. } => {
            format!("ReadonlyArray<{}>", fields_to_ts_object(fields, indent))
        }
        Field::Block { blocks, .. } => {
            if blocks.is_empty() {
                return "readonly Record<string, unknown>[]".to_string();
            }
            let variants: Vec<String> = blocks
                .iter()
                .map(|(variant_key, variant)| match variant {
                    BlockVariant::Inline { fields, .. } => {
                        let pad = " ".repeat(indent + 2);
                        let close = " ".repeat(indent);
                        let mut out = String::from("{\n");
                        let _ = writeln!(
                            out,
                            "{pad}readonly type: {};",
                            ts_string_literal(variant_key)
                        );
                        for (k, f) in fields {
                            let opt = if is_field_required(f) { "" } else { "?" };
                            let ty = field_to_ts(f, indent + 2);
                            let _ = writeln!(out, "{pad}readonly {k}{opt}: {ty};");
                        }
                        let _ = write!(out, "{close}}}");
                        out
                    }
                    BlockVariant::Reference { component } => {
                        format!(
                            "{{ readonly type: {}; readonly component?: {}; readonly record: string }}",
                            ts_string_literal(variant_key),
                            ts_string_literal(component),
                        )
                    }
                })
                .collect();
            format!("ReadonlyArray<{}>", variants.join(" | "))
        }
        Field::Json(json_field) => match json_field.shape {
            JsonShape::Object => "Record<string, unknown>".to_string(),
            JsonShape::Array => "readonly unknown[]".to_string(),
            JsonShape::Any => "unknown".to_string(),
        },
    }
}

fn fields_to_ts_object(fields: &FieldMap, indent: usize) -> String {
    let pad = " ".repeat(indent + 2);
    let close = " ".repeat(indent);
    let mut out = String::from("{\n");
    for (name, field) in fields {
        let opt = if is_field_required(field) { "" } else { "?" };
        let ty = field_to_ts(field, indent + 2);
        let _ = writeln!(out, "{pad}readonly {name}{opt}: {ty};");
    }
    let _ = write!(out, "{close}}}");
    out
}

/// Generates strict, zero-`any` TypeScript definitions from `Registry` (ADR 0082).
pub fn generate_typescript(registry: &Registry) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated by Seder CMS v{} (`seder codegen ts`) — do not edit manually.\n",
        env!("CARGO_PKG_VERSION")
    );
    out.push_str(
        "export interface SederRichTextNode {\n\
         \x20\x20readonly type: string;\n\
         \x20\x20readonly attrs?: Readonly<Record<string, unknown>>;\n\
         \x20\x20readonly content?: readonly SederRichTextNode[];\n\
         \x20\x20readonly marks?: readonly { readonly type: string; readonly attrs?: Readonly<Record<string, unknown>> }[];\n\
         \x20\x20readonly text?: string;\n\
         }\n\n\
         export interface SederRichTextDoc {\n\
         \x20\x20readonly type: 'doc';\n\
         \x20\x20readonly content: readonly SederRichTextNode[];\n\
         }\n\n\
         export interface SederLocationValue {\n\
         \x20\x20readonly lat: number;\n\
         \x20\x20readonly lng: number;\n\
         \x20\x20readonly label?: string | null;\n\
         \x20\x20readonly address?: string | null;\n\
         }\n\n\
         export interface SederVideoValue {\n\
         \x20\x20readonly url: string;\n\
         \x20\x20readonly provider?: string | null;\n\
         \x20\x20readonly title?: string | null;\n\
         \x20\x20readonly thumbnail?: string | null;\n\
         }\n\n\
         export interface SederSeoValue {\n\
         \x20\x20readonly title?: string | null;\n\
         \x20\x20readonly description?: string | null;\n\
         \x20\x20readonly canonical?: string | null;\n\
         \x20\x20readonly noindex?: boolean;\n\
         \x20\x20readonly nofollow?: boolean;\n\
         \x20\x20readonly og_title?: string | null;\n\
         \x20\x20readonly og_description?: string | null;\n\
         }\n\n\
         export interface SederAlternate {\n\
         \x20\x20readonly locale: string;\n\
         \x20\x20readonly slug?: string | null;\n\
         }\n\n\
         export interface SederRecord<TData, TType extends string = string> {\n\
         \x20\x20readonly id: string;\n\
         \x20\x20readonly type: TType;\n\
         \x20\x20readonly data: TData;\n\
         \x20\x20readonly derived_fields: readonly string[];\n\
         \x20\x20readonly seo_overridden_fields: readonly string[];\n\
         \x20\x20readonly created_at: string;\n\
         \x20\x20readonly updated_at: string;\n\
         \x20\x20readonly locale?: string;\n\
         \x20\x20readonly resolved_locale?: string;\n\
         \x20\x20readonly alternates?: readonly SederAlternate[];\n\
         \x20\x20readonly constants?: Readonly<Record<string, unknown>>;\n\
         \x20\x20readonly _expanded?: Readonly<Record<string, unknown>>;\n\
         }\n\n\
         export interface SederListResponse<TRecord> {\n\
         \x20\x20readonly items: readonly TRecord[];\n\
         \x20\x20readonly meta: { readonly limit: number; readonly offset: number; readonly count: number; readonly has_next?: boolean };\n\
         }\n\n",
    );

    let mut content_map_entries = Vec::new();
    for (key, def) in registry.all_types() {
        let type_name = pascal_case(key);
        let data_name = format!("{type_name}Data");
        let record_name = format!("{type_name}Record");
        let _ = writeln!(out, "export interface {data_name} {{");
        for (field_name, field) in &def.fields {
            let opt = if is_field_required(field) { "" } else { "?" };
            let ty = field_to_ts(field, 2);
            let _ = writeln!(out, "  readonly {field_name}{opt}: {ty};");
        }
        if def.seo.is_some() {
            let _ = writeln!(out, "  readonly seo?: SederSeoValue;");
        }
        let _ = writeln!(out, "}}\n");
        let _ = writeln!(
            out,
            "export type {record_name} = SederRecord<{data_name}, {}>;\n",
            ts_string_literal(key)
        );
        content_map_entries.push((key.to_string(), record_name));
    }

    if !content_map_entries.is_empty() {
        out.push_str("export interface SederContentMap {\n");
        for (key, record_name) in &content_map_entries {
            let _ = writeln!(out, "  readonly {}: {record_name};", ts_string_literal(key));
        }
        out.push_str("}\n\n");
    }

    for (form_key, form) in &registry.forms {
        let form_name = format!("{}FormSubmission", pascal_case(form_key));
        let _ = writeln!(out, "export interface {form_name} {{");
        for (field_name, field) in &form.fields {
            let opt = if is_field_required(field) { "" } else { "?" };
            let ty = field_to_ts(field, 2);
            let _ = writeln!(out, "  readonly {field_name}{opt}: {ty};");
        }
        let _ = writeln!(out, "}}\n");
    }

    out
}

/// Runs `seder codegen ts|openapi [--out <path>] [--schema <path>] [--force]`.
pub fn run_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let target = args
        .get(2)
        .map(String::as_str)
        .ok_or("usage: seder codegen ts|openapi [--out <path>] [--schema <path>] [--force]")?;
    let mut out_path: Option<std::path::PathBuf> = None;
    let mut force = false;
    let mut schema_path =
        std::env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
    let mut idx = 3;
    while idx < args.len() {
        match args[idx].as_str() {
            "--out" | "-o" => {
                idx += 1;
                let path = args.get(idx).ok_or("--out requires a file path")?;
                out_path = Some(std::path::PathBuf::from(path));
            }
            "--schema" => {
                idx += 1;
                let path = args.get(idx).ok_or("--schema requires a file path")?;
                schema_path = path.clone();
            }
            "--force" => force = true,
            other => return Err(format!("unknown codegen option '{other}'").into()),
        }
        idx += 1;
    }
    let loaded = crate::schema_files::load(std::path::Path::new(&schema_path), None)?;
    let rendered = match target {
        "ts" | "typescript" => generate_typescript(&loaded.registry),
        "openapi" => serde_json::to_string_pretty(&generate_openapi(&loaded.registry))? + "\n",
        other => {
            return Err(format!(
                "unsupported codegen target '{other}' (expected 'ts' or 'openapi')"
            )
            .into())
        }
    };
    if let Some(path) = out_path {
        if path.exists() && !force {
            return Err(format!(
                "'{}' already exists; pass --force to overwrite",
                path.display()
            )
            .into());
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&path, rendered)?;
        println!("Wrote {} definitions to {}", target, path.display());
    } else {
        print!("{rendered}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_registry() -> Registry {
        let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
    fields:
      title: { type: text, required: true, max_length: 140 }
      slug: { type: slug, uses: title }
      status_tag:
        type: select
        options: { draft: Draft, featured: Featured }
      cover: { type: image }
      author: { type: relation, to: authors }
      body: { type: richtext }
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_title: { type: text, required: true }
forms:
  contact:
    name: Contact
    fields:
      email: { type: email, required: true }
      message: { type: textarea, required: true }
"#;
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn openapi_spec_emits_paths_and_typed_schemas() {
        let registry = sample_registry();
        let spec = generate_openapi(&registry);
        assert_eq!(spec["openapi"], "3.1.0");
        assert!(spec["paths"]["/api/v1/content/articles"]["get"].is_object());
        assert!(spec["paths"]["/api/v1/content/articles/by-slug/{slug}"]["get"].is_object());
        assert!(spec["paths"]["/api/v1/singletons/site_settings"]["get"].is_object());
        assert!(spec["paths"]["/api/v1/forms/contact/submissions"]["post"].is_object());
        let articles_data = &spec["components"]["schemas"]["ArticlesData"];
        assert_eq!(articles_data["properties"]["title"]["maxLength"], 140);
        assert_eq!(
            articles_data["properties"]["seo"]["$ref"],
            "#/components/schemas/SederSeoValue"
        );
    }

    #[test]
    fn typescript_codegen_emits_strict_interfaces_without_any() {
        let registry = sample_registry();
        let ts = generate_typescript(&registry);
        assert!(ts.contains("export interface ArticlesData"));
        assert!(ts.contains("readonly title: string;"));
        assert!(ts.contains("readonly status_tag?: \"draft\" | \"featured\";"));
        assert!(ts.contains("readonly seo?: SederSeoValue;"));
        assert!(
            ts.contains("export type ArticlesRecord = SederRecord<ArticlesData, \"articles\">;")
        );
        assert!(ts.contains("export interface SederContentMap"));
        assert!(ts.contains("export interface ContactFormSubmission"));
        assert!(!ts.contains(": any"));
    }
}

/// `--out` refuses to overwrite an existing file unless `--force` is given. The check
/// is in the command, so a mistyped path does not replace a file the operator keeps.
#[test]
fn codegen_out_refuses_to_overwrite_without_force() {
    let dir = std::env::temp_dir().join(format!("seder-codegen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("keep.ts");
    std::fs::write(&target, "operator file").unwrap();
    let schema = dir.join("contenttypes.yaml");
    std::fs::write(
        &schema,
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
    )
    .unwrap();
    let args = |extra: &[&str]| {
        let mut v = vec![
            "seder".to_string(),
            "codegen".to_string(),
            "ts".to_string(),
            "--out".to_string(),
            target.display().to_string(),
            "--schema".to_string(),
            schema.display().to_string(),
        ];
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    };
    let refused = run_cli(&args(&[])).unwrap_err().to_string();
    assert!(refused.contains("--force"), "{refused}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "operator file");
    run_cli(&args(&["--force"])).unwrap();
    assert_ne!(std::fs::read_to_string(&target).unwrap(), "operator file");
    let _ = std::fs::remove_dir_all(&dir);
}
