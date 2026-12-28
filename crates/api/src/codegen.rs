//! `OpenAPI` 3.1 specification and strict TypeScript type codegen from `Registry` (ADR 0082).

use schema::{BlockVariant, DatePrecision, Field, FieldMap, JsonShape, RecordType, Registry};
use serde_json::{json, Map, Value};
use std::fmt::Write as _;

/// Converts a `snake_case` or kebab-case identifier to `PascalCase` (e.g. `blog_posts` -> `BlogPosts`).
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
        Field::Menu(menu) => menu.required,
    }
}

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
        Field::Date { precision, .. } => match precision {
            DatePrecision::Day => json!({ "type": "string", "format": "date" }),
            DatePrecision::Month => {
                json!({ "type": "string", "pattern": "^\\d{4}-(0[1-9]|1[0-2])$" })
            }
            DatePrecision::Year => json!({ "type": "string", "pattern": "^\\d{4}$" }),
        },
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
        Field::Menu(_) => json!({
            "type": "array",
            "items": { "$ref": "#/components/schemas/SederMenuItem" }
        }),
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
                        json!({
                            "type": "object",
                            "properties": {
                                "type": { "const": variant_key },
                                "data": fields_to_openapi_object(fields, registry)
                            },
                            "required": ["type", "data"],
                            "additionalProperties": false
                        })
                    }
                    BlockVariant::Reference { component } => {
                        json!({
                            "type": "object",
                            "properties": {
                                "type": { "const": variant_key },
                                "ref": {
                                    "type": "string",
                                    "minLength": 1,
                                    "description": format!("ID of a '{component}' component record")
                                }
                            },
                            "required": ["type", "ref"],
                            "additionalProperties": false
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
    obj.insert("additionalProperties".into(), json!(false));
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

/// Generates an `OpenAPI` 3.1.0 specification reflecting the active `Registry`.
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
    let menu_label = json!({ "oneOf": [
        { "type": "string" },
        { "type": "object", "additionalProperties": { "type": "string" } }
    ] });
    let menu_locales = json!({ "type": "array", "items": { "type": "string" }, "minItems": 1 });
    schemas.insert(
        "SederMenuItem".into(),
        json!({
            "type": "object",
            "description": "A menu item as stored. Expand the field for the finished menu of one language.",
            "properties": {
                "label": menu_label,
                "record": {
                    "type": "object",
                    "properties": { "type": { "type": "string" }, "id": { "type": "string" } },
                    "required": ["type", "id"],
                    "additionalProperties": false
                },
                "url": { "type": "string" },
                "new_tab": { "type": "boolean" },
                "locales": {
                    "type": "object",
                    "properties": { "only": menu_locales, "except": menu_locales },
                    "minProperties": 1,
                    "maxProperties": 1,
                    "additionalProperties": false
                },
                "children": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/SederMenuItem" }
                }
            },
            "additionalProperties": false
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
                "code": { "type": "string" },
                "detail": { "type": "string" },
                "errors": {}
            },
            "required": ["type", "title", "status", "code", "detail"]
        }),
    );
    schemas.insert(
        "SederAlternate".into(),
        json!({
            "type": "object",
            "properties": {
                "locale": { "type": "string" },
                "slug": { "type": ["string", "null"] },
                "is_default": { "type": "boolean" }
            },
            "required": ["locale", "is_default"]
        }),
    );
    schemas.insert(
        "SederRecordEnvelope".into(),
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "revision": { "type": "integer", "minimum": 1 },
                "status": { "type": "string", "enum": ["draft", "published", "changed"] },
                "type": { "type": "string" },
                "data": { "type": "object" },
                "derived_fields": { "type": "array", "items": { "type": "string" } },
                "seo_overridden_fields": { "type": "array", "items": { "type": "string" } },
                "created_at": { "type": "string" },
                "updated_at": { "type": "string" },
                "locale": { "type": ["string", "null"] },
                "base_id": { "type": ["string", "null"] },
                "requested_locale": { "type": ["string", "null"] },
                "resolved_locale": { "type": ["string", "null"] },
                "field_locales": { "type": "object", "additionalProperties": { "type": "string" } },
                "alternates": { "type": "array", "items": { "$ref": "#/components/schemas/SederAlternate" } },
                "constants": { "type": "object", "additionalProperties": true },
                "_expanded": { "type": "object", "additionalProperties": true }
            },
            "required": [
                "id",
                "revision",
                "type",
                "data",
                "derived_fields",
                "seo_overridden_fields",
                "created_at",
                "updated_at"
            ]
        }),
    );

    let mut paths = Map::new();
    let problem_content = json!({
        "application/problem+json": {
            "schema": { "$ref": "#/components/schemas/SederProblemDetails" }
        }
    });
    let draft_param = json!({
        "name": "draft",
        "in": "query",
        "description": "Set to true with bearer authentication to read unpublished draft state.",
        "schema": { "type": "boolean", "default": false }
    });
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
    let if_match_param = json!({
        "name": "If-Match",
        "in": "header",
        "description": "Optimistic concurrency precondition: quoted revision (for example \"3\"), verbatim draft ETag (\"3-<hex>\"), or *. Enforces revision-based optimistic locking across representations; use If-None-Match for representation-hash HTTP caching.",
        "schema": { "type": "string" }
    });
    let idempotency_key_param = json!({
        "name": "Idempotency-Key",
        "in": "header",
        "description": "Optional caller-supplied key (1-255 visible ASCII characters) to make retries idempotent.",
        "schema": { "type": "string", "minLength": 1, "maxLength": 255 }
    });
    let id_path_param = json!({
        "name": "id",
        "in": "path",
        "required": true,
        "schema": { "type": "string" }
    });
    let locale_path_param = json!({
        "name": "locale",
        "in": "path",
        "required": true,
        "schema": { "type": "string" }
    });
    let revision_path_param = json!({
        "name": "revision",
        "in": "path",
        "required": true,
        "schema": { "type": "integer", "minimum": 1 }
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
                        "summary": format!("Get {} singleton", def.name),
                        "parameters": [draft_param, locale_param, format_param, expand_param],
                        "responses": {
                            "200": {
                                "description": "Singleton record",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
        } else if !registry.components.contains_key(key) {
            paths.insert(
                format!("/api/v1/content/{key}"),
                json!({
                    "get": {
                        "summary": format!("List {}", def.name),
                        "parameters": [
                            draft_param,
                            { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 10, "minimum": 1, "maximum": 100 } },
                            { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0, "minimum": 0 } },
                            locale_param,
                            { "name": "sort", "in": "query", "schema": { "type": "string" } },
                            { "name": "references_id", "in": "query", "schema": { "type": "string" } },
                            { "name": "filter", "in": "query", "schema": { "type": "string" } },
                            { "name": "predicates", "in": "query", "schema": { "type": "string" } },
                            { "name": "total", "in": "query", "schema": { "type": "boolean", "default": false }, "description": "Also report meta.total, the number of matches." },
                            expand_param,
                        ],
                        "responses": {
                            "200": {
                                "description": "Paginated list of records",
                                "headers": {
                                    "Link": {
                                        "description": "RFC 8288 pagination links (rel=\"first\", rel=\"prev\", rel=\"next\") when multiple pages exist",
                                        "schema": { "type": "string" }
                                    }
                                },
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
                                                        "has_next": { "type": "boolean" },
                                                        "total": { "type": "integer" }
                                                    },
                                                    "required": ["limit", "offset", "count", "has_next"]
                                                }
                                            },
                                            "required": ["items", "meta"]
                                        }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "400": { "description": "Bad Request", "content": problem_content }
                        }
                    },
                    "post": {
                        "summary": format!("Create a draft {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [idempotency_key_param],
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "data": { "$ref": format!("#/components/schemas/{data_schema_name}") },
                                            "locale": { "type": ["string", "null"] },
                                            "base_id": { "type": ["string", "null"] },
                                            "publish": { "type": "boolean", "default": false }
                                        },
                                        "required": ["data"]
                                    }
                                }
                            }
                        },
                        "responses": {
                            "201": {
                                "description": "Draft created",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "409": { "description": "Conflict", "content": problem_content },
                            "422": { "description": "Validation error", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}"),
                json!({
                    "get": {
                        "summary": format!("Get {} by ID", def.singular_name),
                        "parameters": [
                            id_path_param,
                            draft_param,
                            locale_param,
                            format_param,
                            expand_param,
                        ],
                        "responses": {
                            "200": {
                                "description": "Record",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    },
                    "put": {
                        "summary": format!("Update a draft {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, if_match_param],
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "data": { "$ref": format!("#/components/schemas/{data_schema_name}") },
                                            "publish": { "type": "boolean", "default": false },
                                            "expected_revision": { "type": ["integer", "null"] }
                                        },
                                        "required": ["data"]
                                    }
                                }
                            }
                        },
                        "responses": {
                            "200": {
                                "description": "Draft updated",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": format!("#/components/schemas/{record_schema_name}") }
                                    }
                                }
                            },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "409": { "description": "Conflict", "content": problem_content },
                            "422": { "description": "Validation error", "content": problem_content }
                        }
                    },
                    "delete": {
                        "summary": format!("Move {} to Trash", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param],
                        "responses": {
                            "204": { "description": "Moved to Trash" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "409": { "description": "Record is still referenced", "content": problem_content }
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
                            "307": {
                                "description": "A former slug: Location is this endpoint with the present slug",
                                "headers": { "Location": { "schema": { "type": "string" } } }
                            },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/publish"),
                json!({
                    "post": {
                        "summary": format!("Publish {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, if_match_param, idempotency_key_param],
                        "responses": {
                            "200": { "description": "Published" },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "409": { "description": "Conflict", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/unpublish"),
                json!({
                    "post": {
                        "summary": format!("Unpublish {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, idempotency_key_param],
                        "responses": {
                            "200": { "description": "Unpublished" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "409": { "description": "Conflict", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/schedule"),
                json!({
                    "get": {
                        "summary": format!("Get publication schedule for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param],
                        "responses": {
                            "200": { "description": "Publication schedule" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    },
                    "put": {
                        "summary": format!("Set or clear publication schedule for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param],
                        "responses": {
                            "200": { "description": "Schedule updated" },
                            "400": { "description": "Bad Request", "content": problem_content },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "409": { "description": "Conflict", "content": problem_content }
                        }
                    }
                }),
            );
            for (suffix, action_label) in [
                ("review/request", "Request editorial review"),
                ("review/approve", "Approve pending editorial review"),
                ("review/reject", "Reject pending editorial review"),
            ] {
                paths.insert(
                    format!("/api/v1/content/{key}/{{id}}/{suffix}"),
                    json!({
                        "post": {
                            "summary": format!("{action_label} for {}", def.singular_name),
                            "security": [{ "bearerAuth": [] }],
                            "parameters": [id_path_param],
                            "responses": {
                                "200": { "description": "Review state updated" },
                                "401": { "description": "Unauthorised", "content": problem_content },
                                "403": { "description": "Forbidden", "content": problem_content },
                                "404": { "description": "Not Found", "content": problem_content },
                                "409": { "description": "Conflict", "content": problem_content }
                            }
                        }
                    }),
                );
            }
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/translations/{{locale}}"),
                json!({
                    "put": {
                        "summary": format!("Save locale translation for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, locale_path_param],
                        "responses": {
                            "200": { "description": "Translation saved" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content },
                            "422": { "description": "Validation error", "content": problem_content }
                        }
                    },
                    "delete": {
                        "summary": format!("Delete locale translation for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, locale_path_param],
                        "responses": {
                            "204": { "description": "Translation deleted" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/translations/{{locale}}/publish"),
                json!({
                    "post": {
                        "summary": format!("Publish locale translation for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, locale_path_param],
                        "responses": {
                            "200": { "description": "Translation published" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/translations/{{locale}}/unpublish"),
                json!({
                    "post": {
                        "summary": format!("Unpublish locale translation for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, locale_path_param],
                        "responses": {
                            "200": { "description": "Translation unpublished" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/revisions"),
                json!({
                    "get": {
                        "summary": format!("List revisions for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param],
                        "responses": {
                            "200": { "description": "Revision list" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/revisions/{{revision}}/restore"),
                json!({
                    "post": {
                        "summary": format!("Restore a historical revision for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param, revision_path_param],
                        "responses": {
                            "200": { "description": "Revision restored as new draft" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
                        }
                    }
                }),
            );
            paths.insert(
                format!("/api/v1/content/{key}/{{id}}/preview-token"),
                json!({
                    "post": {
                        "summary": format!("Mint a signed preview token for {}", def.singular_name),
                        "security": [{ "bearerAuth": [] }],
                        "parameters": [id_path_param],
                        "responses": {
                            "200": { "description": "Signed preview token" },
                            "401": { "description": "Unauthorised", "content": problem_content },
                            "403": { "description": "Forbidden", "content": problem_content },
                            "404": { "description": "Not Found", "content": problem_content }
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
            format!("/api/v1/forms/{form_key}"),
            json!({
                "get": {
                    "summary": format!("Get '{}' form definition", form.name),
                    "responses": {
                        "200": { "description": "Form definition" },
                        "404": { "description": "Not Found", "content": problem_content }
                    }
                }
            }),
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
                        "422": { "description": "Validation error", "content": problem_content },
                        "429": { "description": "Rate limited", "content": problem_content }
                    }
                }
            }),
        );
    }

    paths.insert(
        "/api/v1/preview/{token}".into(),
        json!({
            "get": {
                "summary": "Redeem a signed consumer draft preview token",
                "parameters": [
                    { "name": "token", "in": "path", "required": true, "schema": { "type": "string" } },
                    locale_param,
                    format_param,
                    expand_param
                ],
                "responses": {
                    "200": { "description": "Draft preview record" },
                    "401": { "description": "Expired or invalid preview token", "content": problem_content },
                    "404": { "description": "Not Found", "content": problem_content }
                }
            }
        }),
    );
    schemas.insert(
        "SederSearchHit".into(),
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "type": { "type": "string" },
                "locale": { "type": ["string", "null"] },
                "title": { "type": "string" },
                "slug": { "type": ["string", "null"] },
                "rank": { "type": "number" },
                "snippet": { "type": ["string", "null"] }
            },
            "required": ["id", "type", "title", "rank"]
        }),
    );
    schemas.insert(
        "SederSearchResponse".into(),
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "results": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/SederSearchHit" }
                },
                "meta": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer" },
                        "offset": { "type": "integer" },
                        "has_next": { "type": "boolean" }
                    },
                    "required": ["limit", "offset", "has_next"]
                }
            },
            "required": ["query", "results", "meta"]
        }),
    );
    paths.insert(
        "/api/v1/search".into(),
        json!({
            "get": {
                "summary": "Full-text search across published records",
                "parameters": [
                    { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                    { "name": "type", "in": "query", "schema": { "type": "string" } },
                    locale_param,
                    { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 20, "minimum": 1, "maximum": 50 } },
                    { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0, "minimum": 0, "maximum": 1000 } }
                ],
                "responses": {
                    "200": {
                        "description": "Search results",
                        "headers": {
                            "Link": {
                                "description": "RFC 8288 pagination links (rel=\"first\", rel=\"prev\", rel=\"next\") when multiple pages exist",
                                "schema": { "type": "string" }
                            }
                        },
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/SederSearchResponse" }
                            }
                        }
                    },
                    "400": { "description": "Bad Request", "content": problem_content }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/search/suggest".into(),
        json!({
            "get": {
                "summary": "Prefix autocomplete suggestions across published records",
                "parameters": [
                    { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                    { "name": "type", "in": "query", "schema": { "type": "string" } },
                    locale_param,
                    { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 8, "minimum": 1, "maximum": 20 } }
                ],
                "responses": {
                    "200": { "description": "Autocomplete suggestions" },
                    "400": { "description": "Bad Request", "content": problem_content }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/openapi.json".into(),
        json!({
            "get": {
                "summary": "OpenAPI 3.1.0 specification generated from the active YAML schema",
                "responses": {
                    "200": { "description": "OpenAPI 3.1.0 JSON document" }
                }
            }
        }),
    );
    schemas.insert(
        "SederManifestReference".into(),
        json!({
            "type": "object",
            "properties": {
                "type": { "type": "string" },
                "id": { "type": "string" }
            },
            "required": ["type", "id"]
        }),
    );
    schemas.insert(
        "SederManifestItem".into(),
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "type": { "type": "string" },
                "slug": { "type": ["string", "null"] },
                "locale": { "type": ["string", "null"] },
                "resolved_locale": { "type": ["string", "null"] },
                "revision": { "type": "integer", "minimum": 1 },
                "updated_at": { "type": "string" },
                "content_hash": { "type": "string" },
                "references": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/SederManifestReference" }
                }
            },
            "required": ["id", "type", "revision", "updated_at", "content_hash", "references"]
        }),
    );
    schemas.insert(
        "SederManifest".into(),
        json!({
            "type": "object",
            "properties": {
                "schema_version": { "type": "string" },
                "items": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/SederManifestItem" }
                }
            },
            "required": ["schema_version", "items"]
        }),
    );
    paths.insert(
        "/api/v1/schema.json".into(),
        json!({
            "get": {
                "summary": "Standalone JSON Schema Draft 2020-12 for the active content model and forms",
                "responses": {
                    "200": { "description": "JSON Schema Draft 2020-12 document" },
                    "304": { "description": "Not Modified (matching If-None-Match ETag)" }
                }
            }
        }),
    );
    paths.insert(
        "/api/v1/manifest".into(),
        json!({
            "get": {
                "summary": "Incremental build manifest of published records with content hashes and dependency references",
                "parameters": [
                    { "name": "type", "in": "query", "schema": { "type": "string" } },
                    locale_param
                ],
                "responses": {
                    "200": {
                        "description": "Published content manifest",
                        "headers": {
                            "Link": {
                                "description": "RFC 8288 link to the standalone JSON Schema Draft 2020-12 (rel=\"describedby\")",
                                "schema": { "type": "string" }
                            }
                        },
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/SederManifest" }
                            }
                        }
                    },
                    "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                    "400": { "description": "Bad Request", "content": problem_content },
                    "404": { "description": "Unknown content type", "content": problem_content }
                }
            }
        }),
    );
    schemas.insert(
        "SederSlugRedirect".into(),
        json!({
            "type": "object",
            "properties": {
                "type": { "type": "string" },
                "id": { "type": "string" },
                "locale": { "type": ["string", "null"] },
                "from": { "type": "string" },
                "to": { "type": "string" }
            },
            "required": ["type", "id", "locale", "from", "to"]
        }),
    );
    paths.insert(
        "/api/v1/redirects".into(),
        json!({
            "get": {
                "summary": "Former slugs of public records, each with the present slug",
                "parameters": [
                    { "name": "type", "in": "query", "schema": { "type": "string" } },
                    locale_param,
                    { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 100, "default": 100 } },
                    { "name": "offset", "in": "query", "schema": { "type": "integer", "minimum": 0, "default": 0 } }
                ],
                "responses": {
                    "200": {
                        "description": "Former and present slugs",
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "items": {
                                            "type": "array",
                                            "items": { "$ref": "#/components/schemas/SederSlugRedirect" }
                                        },
                                        "meta": {
                                            "type": "object",
                                            "properties": {
                                                "limit": { "type": "integer" },
                                                "offset": { "type": "integer" },
                                                "count": { "type": "integer" },
                                                "has_next": { "type": "boolean" }
                                            },
                                            "required": ["limit", "offset", "count", "has_next"]
                                        }
                                    },
                                    "required": ["items", "meta"]
                                }
                            }
                        }
                    },
                    "304": { "description": "Not Modified (matching If-None-Match ETag)" },
                    "400": { "description": "Bad Request", "content": problem_content },
                    "404": { "description": "Unknown content type", "content": problem_content }
                }
            }
        }),
    );
    schemas.insert(
        "SederAuditEvent".into(),
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "timestamp": { "type": "string" },
                "actor_id": { "type": ["string", "null"] },
                "actor_username": { "type": "string" },
                "action": { "type": "string" },
                "resource_type": { "type": "string" },
                "resource_id": { "type": "string" },
                "details": {}
            },
            "required": ["id", "timestamp", "actor_username", "action", "resource_type", "resource_id", "details"]
        }),
    );
    schemas.insert(
        "SederAuditListResponse".into(),
        json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": { "$ref": "#/components/schemas/SederAuditEvent" }
                },
                "meta": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer" },
                        "offset": { "type": "integer" },
                        "count": { "type": "integer" },
                        "has_next": { "type": "boolean" }
                    },
                    "required": ["limit", "offset", "count", "has_next"]
                }
            },
            "required": ["items", "meta"]
        }),
    );
    paths.insert(
        "/api/v1/audit".into(),
        json!({
            "get": {
                "summary": "List recent audit events (administrators only)",
                "security": [{ "bearerAuth": [] }],
                "parameters": [
                    { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50, "minimum": 1, "maximum": 200 } },
                    { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0, "minimum": 0 } }
                ],
                "responses": {
                    "200": {
                        "description": "Audit events",
                        "headers": {
                            "Link": {
                                "description": "RFC 8288 pagination links (rel=\"first\", rel=\"prev\", rel=\"next\") when multiple pages exist",
                                "schema": { "type": "string" }
                            }
                        },
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/SederAuditListResponse" }
                            }
                        }
                    },
                    "401": { "description": "Unauthorised", "content": problem_content },
                    "403": { "description": "Forbidden", "content": problem_content }
                }
            }
        }),
    );

    json!({
        "openapi": "3.1.0",
        "jsonSchemaDialect": "https://json-schema.org/draft/2020-12/schema",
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
        Field::Menu(_) => "readonly SederMenuItem[]".to_string(),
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
                        let data_ts = fields_to_ts_object(fields, indent + 2);
                        format!(
                            "{{\n{pad}readonly type: {};\n{pad}readonly data: {data_ts};\n{close}}}",
                            ts_string_literal(variant_key),
                        )
                    }
                    BlockVariant::Reference { .. } => {
                        format!(
                            "{{ readonly type: {}; readonly ref: string }}",
                            ts_string_literal(variant_key),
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
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
         export interface SederRecordCard extends SederRichTextNode {\n\
         \x20\x20readonly type: 'record';\n\
         \x20\x20readonly attrs: { readonly type: string; readonly id: string };\n\
         }\n\n\
         export interface SederMenuItem {\n\
         \x20\x20readonly label?: string | Readonly<Record<string, string>>;\n\
         \x20\x20readonly record?: { readonly type: string; readonly id: string };\n\
         \x20\x20readonly url?: string;\n\
         \x20\x20readonly new_tab?: boolean;\n\
         \x20\x20readonly locales?: { readonly only: readonly string[] } | { readonly except: readonly string[] };\n\
         \x20\x20readonly children?: readonly SederMenuItem[];\n\
         }\n\n\
         export interface SederMenuEntry {\n\
         \x20\x20readonly kind: 'record' | 'url' | 'heading';\n\
         \x20\x20readonly label: string;\n\
         \x20\x20readonly record?: { readonly type: string; readonly id: string; readonly slug?: string };\n\
         \x20\x20readonly url?: string;\n\
         \x20\x20readonly new_tab?: true;\n\
         \x20\x20readonly children: readonly SederMenuEntry[];\n\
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
         \x20\x20readonly meta: { readonly limit: number; readonly offset: number; readonly count: number; readonly has_next?: boolean; readonly total?: number };\n\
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

/// Rewrites JSON Pointer `$ref` prefixes (e.g. `#/components/schemas/` -> `#/$defs/`) so
/// `OpenAPI` 3.1 and standalone JSON Schema Draft 2020-12 share one schema generator.
fn rewrite_schema_refs(value: Value, from_prefix: &str, to_prefix: &str) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    if k == "$ref" {
                        if let Value::String(s) = v {
                            if let Some(rest) = s.strip_prefix(from_prefix) {
                                return (k, Value::String(format!("{to_prefix}{rest}")));
                            }
                            return (k, Value::String(s));
                        }
                    }
                    (k, rewrite_schema_refs(v, from_prefix, to_prefix))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| rewrite_schema_refs(item, from_prefix, to_prefix))
                .collect(),
        ),
        other => other,
    }
}

/// Generates a standalone JSON Schema Draft 2020-12 document describing every content
/// type and form in `registry` (ADR 0095).
pub fn generate_json_schema(registry: &Registry) -> Value {
    let openapi = generate_openapi(registry);
    let defs = openapi
        .get("components")
        .and_then(|c| c.get("schemas"))
        .cloned()
        .map_or_else(
            || Value::Object(Map::new()),
            |schemas| rewrite_schema_refs(schemas, "#/components/schemas/", "#/$defs/"),
        );

    let record_refs: Vec<Value> = registry
        .all_types()
        .map(|(key, _)| json!({ "$ref": format!("#/$defs/{}Record", pascal_case(key)) }))
        .collect();

    let mut root = Map::new();
    root.insert(
        "$schema".into(),
        Value::String("https://json-schema.org/draft/2020-12/schema".into()),
    );
    root.insert(
        "$id".into(),
        Value::String("https://seder.cms/schemas/content-model.json".into()),
    );
    root.insert(
        "title".into(),
        Value::String("Seder CMS Content Model".into()),
    );
    root.insert(
        "description".into(),
        Value::String(
            "Standalone JSON Schema Draft 2020-12 generated from contenttypes.yaml (ADR 0095)."
                .into(),
        ),
    );
    if !record_refs.is_empty() {
        root.insert("oneOf".into(), Value::Array(record_refs));
    }
    root.insert("$defs".into(), defs);
    Value::Object(root)
}

/// Generates a JSON Schema Draft 2020-12 describing Seder's `contenttypes.yaml` schema
/// format for IDE autocompletion and offline CI validation (ADR 0095).
#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
pub fn generate_config_schema() -> Value {
    let field_types = [
        "text",
        "textarea",
        "richtext",
        "slug",
        "date",
        "datetime",
        "email",
        "url",
        "number",
        "select",
        "integer",
        "boolean",
        "set",
        "collection",
        "block",
        "relation",
        "file",
        "image",
        "table",
        "video",
        "json",
        "menu",
        "location",
    ];
    let locales_config = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["default", "supported"],
        "properties": {
            "default": { "type": "string", "minLength": 1 },
            "supported": {
                "type": "array",
                "minItems": 1,
                "items": { "type": "string", "minLength": 1 }
            },
            "fallbacks": {
                "type": "object",
                "additionalProperties": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1 }
                }
            }
        }
    });
    let localisation_policy = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "mode": { "type": "string", "enum": ["shared", "fields", "document"] },
            "fallback": { "type": "string", "enum": ["none", "default", "chain"] },
            "public_fallback": { "type": "string", "enum": ["none", "default", "chain"] }
        }
    });
    let seo_preset = json!({
        "oneOf": [
            { "type": "boolean" },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "canonical": { "type": "string" },
                    "noindex": { "type": "string" },
                    "nofollow": { "type": "string" },
                    "og_title": { "type": "string" },
                    "og_description": { "type": "string" }
                }
            }
        ]
    });
    let record_admin = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "layout": { "type": "string", "enum": ["tabs", "sections"] }
        }
    });
    let collection_permissions = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "create": { "type": "array", "items": { "type": "string" } },
            "read": { "type": "array", "items": { "type": "string" } },
            "update": { "type": "array", "items": { "type": "string" } },
            "delete": { "type": "array", "items": { "type": "string" } },
            "publish": { "type": "array", "items": { "type": "string" } },
            "approve": { "type": "array", "items": { "type": "string" } },
            "request_review": { "type": "array", "items": { "type": "string" } },
            "hidden_from_public": { "type": "array", "items": { "type": "string" } }
        }
    });
    let record_type_def = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "singular_name", "fields"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "singular_name": { "type": "string", "minLength": 1 },
            "fields": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/Field" }
            },
            "taxonomies": {
                "type": "array",
                "items": { "type": "string", "minLength": 1 }
            },
            "versioning": { "type": "boolean" },
            "hierarchical": { "type": "boolean" },
            "seo": { "$ref": "#/$defs/SeoPreset" },
            "label": { "type": "string" },
            "localisation": { "$ref": "#/$defs/LocalisationPolicy" },
            "permissions": { "$ref": "#/$defs/CollectionPermissions" },
            "constants": {
                "type": "object",
                "additionalProperties": true
            },
            "admin": { "$ref": "#/$defs/RecordAdmin" },
            "preview_url": { "type": "string" },
            "workflow": { "type": "string", "enum": ["approval"] },
            "publish_on_approve": { "type": "boolean" }
        }
    });
    let field_admin = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "placement": { "type": "string", "enum": ["main", "sidebar"] },
            "tab": { "type": "string" },
            "section": { "type": "string" },
            "collapsible": { "type": "boolean" },
            "collapsed": { "type": "boolean" },
            "display": { "type": "string", "enum": ["table"] },
            "label": { "type": "string" },
            "help": { "type": "string" },
            "hidden": { "type": "boolean" },
            "readonly": { "type": "boolean" }
        }
    });
    let block_variant = json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["fields"],
                "properties": {
                    "fields": {
                        "type": "object",
                        "additionalProperties": { "$ref": "#/$defs/Field" }
                    }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["component"],
                "properties": {
                    "component": { "type": "string", "minLength": 1 }
                }
            }
        ]
    });
    let field_def = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type"],
        "properties": {
            "type": { "type": "string", "enum": field_types },
            "required": { "type": "boolean" },
            "localized": { "type": "boolean" },
            "searchable": { "type": "boolean" },
            "fallback": { "type": "string" },
            "not_before": { "type": "string" },
            "precision": { "type": "string", "enum": ["day", "month", "year"] },
            "timezone": { "type": "string" },
            "max_length": { "type": "integer", "minimum": 1 },
            "min": { "type": "number" },
            "max": { "type": "number" },
            "default": {},
            "uses": { "type": "string" },
            "options": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "multiple": { "type": "boolean" },
            "limit": { "type": "integer", "minimum": 1 },
            "to": { "type": "string" },
            "records": { "type": "array", "items": { "type": "string", "minLength": 1 } },
            "filter": { "type": "object", "additionalProperties": true },
            "accept": { "type": "array", "items": { "type": "string" } },
            "folder": { "type": "string" },
            "fields": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/Field" }
            },
            "blocks": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/BlockVariant" }
            },
            "cells": {
                "type": "array",
                "items": { "type": "string", "enum": ["text", "link", "image"] }
            },
            "header": { "type": "string", "enum": ["none", "row", "column", "both"] },
            "max_rows": { "type": "integer", "minimum": 1 },
            "max_columns": { "type": "integer", "minimum": 1 },
            "caption": { "type": "boolean" },
            "shape": { "type": "string", "enum": ["object", "array", "any"] },
            "write": { "type": "string", "enum": ["api", "all"] },
            "max_bytes": { "type": "integer", "minimum": 1 },
            "max_depth": { "type": "integer", "minimum": 1 },
            "admin": { "$ref": "#/$defs/FieldAdmin" }
        }
    });
    let form_notify = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "to": { "type": "array", "items": { "type": "string" } },
            "subject": { "type": "string" },
            "reply_to": { "type": "string" }
        }
    });
    let form_def = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "fields"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "description": { "type": "string" },
            "submit_label": { "type": "string" },
            "confirmation": { "type": "string" },
            "honeypot": { "type": "string" },
            "notify": { "$ref": "#/$defs/FormNotify" },
            "webhook_url": { "type": "string" },
            "webhook_secret": { "type": "string" },
            "retention_days": { "type": "integer", "minimum": 0 },
            "inbox_roles": { "type": "array", "items": { "type": "string" } },
            "fields": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/Field" }
            }
        }
    });
    let webhook_def = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "url", "events"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "url": { "type": "string", "format": "uri" },
            "secret": { "type": "string" },
            "events": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "string",
                    "enum": [
                        "record.published",
                        "record.unpublished",
                        "record.deleted",
                        "review.requested",
                        "review.decided",
                        "translation.published",
                        "translation.unpublished"
                    ]
                }
            },
            "types": {
                "oneOf": [
                    { "const": "*" },
                    { "type": "array", "items": { "type": "string" } }
                ]
            }
        }
    });
    let source_def = source_schema();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://seder.cms/schemas/contenttypes-config.json",
        "title": "Seder CMS contenttypes.yaml Schema",
        "description": "JSON Schema Draft 2020-12 for validating and editing Seder CMS YAML content models (ADR 0095).",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "imports": {
                "type": "array",
                "description": "Relative YAML files imported into this schema (ADR 0064).",
                "items": { "type": "string", "minLength": 1 }
            },
            "locales": { "$ref": "#/$defs/LocalesConfig" },
            "collections": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/RecordType" }
            },
            "singletons": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/RecordType" }
            },
            "taxonomies": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/RecordType" }
            },
            "components": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/RecordType" }
            },
            "forms": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/FormDefinition" }
            },
            "webhooks": {
                "type": "array",
                "items": { "$ref": "#/$defs/WebhookDefinition" }
            },
            "sources": {
                "type": "object",
                "additionalProperties": { "$ref": "#/$defs/SourceDefinition" }
            }
        },
        "$defs": {
            "LocalesConfig": locales_config,
            "LocalisationPolicy": localisation_policy,
            "SeoPreset": seo_preset,
            "RecordAdmin": record_admin,
            "CollectionPermissions": collection_permissions,
            "RecordType": record_type_def,
            "FieldAdmin": field_admin,
            "BlockVariant": block_variant,
            "Field": field_def,
            "FormNotify": form_notify,
            "FormDefinition": form_def,
            "WebhookDefinition": webhook_def,
            "SourceDefinition": source_def
        }
    })
}

/// The `sources` section (ADR 0102).
fn source_schema() -> Value {
    let auth = |kind: &str, fields: &[&str]| {
        let mut properties = serde_json::Map::new();
        properties.insert("type".into(), json!({ "const": kind }));
        for field in fields {
            // Every other value is a credential, and a literal one is refused.
            let schema = if *field == "name" {
                json!({ "type": "string", "minLength": 1 })
            } else {
                json!({ "type": "string", "pattern": r"^\$\{[A-Za-z0-9_]+\}$" })
            };
            properties.insert((*field).into(), schema);
        }
        let required: Vec<&str> = std::iter::once("type")
            .chain(fields.iter().copied())
            .collect();
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": properties
        })
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type", "url", "every", "map"],
        "properties": {
            "type": { "type": "string", "minLength": 1 },
            "url": { "type": "string", "format": "uri" },
            "auth": {
                "oneOf": [
                    auth("bearer", &["token"]),
                    auth("header", &["name", "value"]),
                    auth("query", &["name", "value"]),
                    auth("basic", &["username", "password"])
                ]
            },
            "mode": { "enum": ["sync"] },
            "every": { "type": "string", "pattern": "^[0-9]+[mhd]$" },
            "items": { "type": "string" },
            "next": { "type": "string" },
            "map": {
                "type": "object",
                "required": ["id"],
                "additionalProperties": { "type": "string" }
            },
            "notify": {
                "type": "array",
                "items": { "type": "string", "format": "email" }
            }
        }
    })
}

/// Generates the deterministic GraphQL Schema Definition Language (SDL) without opening
/// a database (ADR 0095).
pub fn generate_graphql_sdl() -> String {
    let mut sdl = crate::graphql::limited_schema_builder().finish().sdl();
    if !sdl.ends_with('\n') {
        sdl.push('\n');
    }
    sdl
}

/// Runs `seder codegen ts|openapi|json-schema|config-schema|graphql [--out <path>] [--schema <path>] [--force]`.
pub fn run_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let target = args.get(2).map(String::as_str).ok_or(
        "usage: seder codegen ts|openapi|json-schema|config-schema|graphql [--out <path>] [--schema <path>] [--force]",
    )?;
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
                schema_path.clone_from(path);
            }
            "--force" => force = true,
            other => return Err(format!("unknown codegen option '{other}'").into()),
        }
        idx += 1;
    }
    let rendered = match target {
        "config-schema" => serde_json::to_string_pretty(&generate_config_schema())? + "\n",
        "graphql" | "gql" => generate_graphql_sdl(),
        "ts" | "typescript" | "openapi" | "json-schema" => {
            let loaded = crate::schema_files::load(std::path::Path::new(&schema_path), None)?;
            match target {
                "ts" | "typescript" => generate_typescript(&loaded.registry),
                "openapi" => {
                    serde_json::to_string_pretty(&generate_openapi(&loaded.registry))? + "\n"
                }
                "json-schema" => {
                    serde_json::to_string_pretty(&generate_json_schema(&loaded.registry))? + "\n"
                }
                _ => unreachable!(),
            }
        }
        other => {
            return Err(format!(
                "unsupported codegen target '{other}' (expected 'ts', 'openapi', 'json-schema', 'config-schema', or 'graphql')"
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
        serde_saphyr::from_str(yaml).unwrap()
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

    #[test]
    fn json_schema_config_schema_and_graphql_sdl_are_valid_and_deterministic() {
        let registry = sample_registry();
        let json_schema = generate_json_schema(&registry);
        assert_eq!(
            json_schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        assert!(json_schema["$defs"]["ArticlesData"].is_object());
        assert!(json_schema["$defs"]["ArticlesRecord"].is_object());
        assert!(json_schema["$defs"]["ContactFormSubmission"].is_object());
        // Refs inside standalone JSON Schema must point at `$defs`, never OpenAPI components.
        let rendered = serde_json::to_string(&json_schema).unwrap();
        assert!(!rendered.contains("#/components/schemas/"));
        assert!(rendered.contains("#/$defs/SederSeoValue"));

        let config_schema = generate_config_schema();
        assert_eq!(
            config_schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        let field_enum = config_schema["$defs"]["Field"]["properties"]["type"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(field_enum.len(), 23);

        let sdl_a = generate_graphql_sdl();
        let sdl_b = generate_graphql_sdl();
        assert_eq!(sdl_a, sdl_b, "GraphQL SDL export must be deterministic");
        assert!(sdl_a.contains("type QueryRoot"));
        assert!(sdl_a.contains("listDocumentsPage"));
        assert!(sdl_a.contains("searchDocumentsPage"));
        async_graphql::parser::parse_schema(&sdl_a)
            .expect("generated GraphQL SDL must parse cleanly with the GraphQL schema parser");
    }

    /// Validates `schema` against the official Draft 2020-12 meta-schema and compiles an
    /// independent validator via the `jsonschema` crate (dev-dependency only).
    fn compile_draft_2020_12(schema: &Value) -> jsonschema::Validator {
        jsonschema::meta::validate(schema).unwrap_or_else(|error| {
            panic!("generated schema failed Draft 2020-12 meta-schema: {error}")
        });
        jsonschema::draft202012::new(schema).unwrap_or_else(|error| {
            panic!("generated schema failed Draft 2020-12 compilation: {error}")
        })
    }

    /// Compiles a standalone Draft 2020-12 validator rooted at `#/$defs/{def_name}` of `root`.
    fn compile_def_validator(root: &Value, def_name: &str) -> jsonschema::Validator {
        let wrapper = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": root["$defs"],
            "$ref": format!("#/$defs/{def_name}")
        });
        compile_draft_2020_12(&wrapper)
    }

    #[test]
    fn differential_blocks_and_components_agree_between_validator_json_schema_and_typescript() {
        let yaml = r#"
components:
  promo_banner:
    name: Promo Banners
    singular_name: Promo Banner
    fields:
      headline: { type: text, required: true }
collections:
  pages:
    name: Pages
    singular_name: Page
    seo: true
    fields:
      title: { type: text, required: true, max_length: 100 }
      sections:
        type: block
        blocks:
          hero:
            fields:
              heading: { type: text, required: true }
              cta_label: { type: text }
          banner:
            component: promo_banner
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        schema::validate::validate_registry(&registry).unwrap();

        let json_schema = generate_json_schema(&registry);
        let root_validator = compile_draft_2020_12(&json_schema);
        let pages_validator = compile_def_validator(&json_schema, "PagesData");

        // Also ensure every OpenAPI 3.1 component schema compiles as valid Draft 2020-12.
        let openapi = generate_openapi(&registry);
        let openapi_components = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "components": openapi["components"],
            "$ref": "#/components/schemas/PagesData"
        });
        let openapi_pages_validator = compile_draft_2020_12(&openapi_components);

        // Valid payload: inline block uses `{ type, data }`, reference uses `{ type, ref }`.
        let valid_payload = json!({
            "title": "Landing",
            "sections": [
                {
                    "type": "hero",
                    "data": { "heading": "Welcome", "cta_label": "Start" }
                },
                {
                    "type": "banner",
                    "ref": "comp-123"
                }
            ],
            "seo": { "title": "Landing SEO" }
        });
        let valid_envelope = json!({
            "id": "page-1",
            "revision": 1,
            "type": "pages",
            "data": valid_payload,
            "derived_fields": [],
            "seo_overridden_fields": [],
            "created_at": "1700000000",
            "updated_at": "1700000000"
        });
        assert!(
            root_validator.validate(&valid_envelope).is_ok(),
            "root Draft 2020-12 schema must accept canonical PagesRecord envelope: {:?}",
            root_validator.validate(&valid_envelope)
        );
        assert!(
            schema::validate::validate("pages", &valid_payload, &registry).is_ok(),
            "runtime validator must accept canonical block/component shape"
        );
        assert!(
            pages_validator.validate(&valid_payload).is_ok(),
            "independent Draft 2020-12 JSON Schema must accept canonical block/component shape: {:?}",
            pages_validator.validate(&valid_payload)
        );
        assert!(
            openapi_pages_validator.validate(&valid_payload).is_ok(),
            "OpenAPI 3.1 component schema must accept canonical block/component shape: {:?}",
            openapi_pages_validator.validate(&valid_payload)
        );

        // Counterexample 1: flat inline block (old codegen bug) must fail ALL THREE.
        let flat_inline = json!({
            "title": "Landing",
            "sections": [{ "type": "hero", "heading": "Welcome" }]
        });
        assert!(schema::validate::validate("pages", &flat_inline, &registry).is_err());
        assert!(!pages_validator.is_valid(&flat_inline));
        assert!(!openapi_pages_validator.is_valid(&flat_inline));

        // Counterexample 2: `{ type, component, record }` (old codegen bug) must fail ALL THREE.
        let legacy_ref = json!({
            "title": "Landing",
            "sections": [{ "type": "banner", "component": "promo_banner", "record": "comp-123" }]
        });
        assert!(schema::validate::validate("pages", &legacy_ref, &registry).is_err());
        assert!(!pages_validator.is_valid(&legacy_ref));
        assert!(!openapi_pages_validator.is_valid(&legacy_ref));

        // TypeScript output must also match `{ readonly type: "hero"; readonly data: { ... } }`
        // and `{ readonly type: "banner"; readonly ref: string }`.
        let ts = generate_typescript(&registry);
        assert!(
            ts.contains("readonly type: \"hero\";\n    readonly data: {\n"),
            "{ts}"
        );
        assert!(
            ts.contains("{ readonly type: \"banner\"; readonly ref: string }"),
            "{ts}"
        );
        assert!(!ts.contains("readonly record: string"), "{ts}");
    }

    #[test]
    fn differential_config_schema_matches_real_rust_schema_parser_and_starter_yaml() {
        let config_schema = generate_config_schema();
        let validator = compile_draft_2020_12(&config_schema);

        // 1. Validate the repository's real starter schema and kitchen-sink schema.
        let kitchen_sink_yaml = r#"
locales:
  default: en
  supported: [en, pl]
  fallbacks:
    pl: [en]
taxonomies:
  tags:
    name: Tags
    singular_name: Tag
    hierarchical: true
    fields:
      title: { type: text, required: true }
components:
  callout:
    name: Callouts
    singular_name: Callout
    fields:
      body: { type: textarea, required: true }
collections:
  articles:
    name: Articles
    singular_name: Article
    taxonomies: [tags]
    versioning: true
    seo:
      title: title
      description: summary
    workflow: approval
    publish_on_approve: true
    admin:
      layout: sections
    permissions:
      approve: [admin]
      request_review: [editor, admin]
      hidden_from_public: [internal_notes]
    localisation:
      mode: fields
      fallback: chain
      public_fallback: default
    fields:
      links: { type: menu, records: [articles], max_depth: 2 }
      title:
        type: text
        required: true
        localized: true
        searchable: true
        admin: { placement: main, tab: Content, section: Header, collapsible: true, label: Title }
      summary: { type: textarea, max_length: 300 }
      internal_notes: { type: textarea }
      cover: { type: image, folder: hero-images, accept: [jpg, webp] }
      specs:
        type: table
        cells: [text, link]
        header: row
        max_rows: 20
        max_columns: 6
        caption: true
      blocks:
        type: block
        blocks:
          note:
            fields:
              text: { type: text, required: true }
          box:
            component: callout
forms:
  contact:
    name: Contact
    submit_label: Send
    confirmation: Thanks!
    webhook_url: https://example.invalid/form-hook
    retention_days: 90
    notify:
      to: [ops@example.invalid]
      subject: New contact
    fields:
      email: { type: email, required: true }
webhooks:
  - name: rebuild
    url: https://example.invalid/hook
    events: [record.published, review.decided]
    types: "*"
"#;
        // Must pass Rust Registry parser + validator AND independent Draft 2020-12 config-schema.
        let reg = Registry::from_yaml(kitchen_sink_yaml).unwrap();
        schema::validate::validate_registry(&reg).unwrap();
        let kitchen_json: Value = serde_saphyr::from_str(kitchen_sink_yaml).unwrap();
        assert!(
            validator.validate(&kitchen_json).is_ok(),
            "independent Draft 2020-12 config-schema must accept valid kitchen-sink YAML: {:?}",
            validator.validate(&kitchen_json)
        );

        // The external source example, with credentials the example does not need.
        let example = include_str!("../../../examples/external-source/contenttypes.yaml");
        let example = format!(
            "{example}    auth: {{ type: basic, username: \"${{USER}}\", password: \"${{PASSWORD}}\" }}\n    notify: [ops@example.invalid]\n"
        );
        schema::validate::validate_registry(&Registry::from_yaml(&example).unwrap()).unwrap();
        let doc: Value = serde_saphyr::from_str(&example).unwrap();
        assert!(
            validator.validate(&doc).is_ok(),
            "{:?}",
            validator.validate(&doc)
        );

        // Also validate the workspace root contenttypes.yaml if present.
        let root_yaml_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contenttypes.yaml");
        if root_yaml_path.is_file() {
            let text = std::fs::read_to_string(&root_yaml_path).unwrap();
            let doc: Value = serde_saphyr::from_str(&text).unwrap();
            assert!(
                validator.validate(&doc).is_ok(),
                "independent Draft 2020-12 config-schema must accept repository contenttypes.yaml: {:?}",
                validator.validate(&doc)
            );
        }

        // Negative cases: MUST be rejected by BOTH Rust parser and independent config-schema.
        let invalid_cases = [
            // Legacy bogus workflow object
            r#"
collections:
  a:
    name: A
    singular_name: A
    workflow: { require_approval: true }
    fields:
      title: { type: text }
"#,
            // Non-existent webhook event name
            r#"
webhooks:
  - name: bad
    url: https://example.invalid/hook
    events: [review.approved]
"#,
            // Missing required singular_name
            r#"
collections:
  a:
    name: A
    fields:
      title: { type: text }
"#,
        ];
        for invalid_yaml in invalid_cases {
            assert!(
                Registry::from_yaml(invalid_yaml).is_err(),
                "Rust parser must reject invalid YAML:\n{invalid_yaml}"
            );
            let doc: Value = serde_saphyr::from_str(invalid_yaml).unwrap();
            assert!(
                !validator.is_valid(&doc),
                "independent Draft 2020-12 config-schema must reject invalid YAML:\n{invalid_yaml}"
            );
        }
    }

    #[test]
    fn openapi_3_1_document_is_structurally_valid_and_all_schemas_compile_under_draft_2020_12() {
        fn collect_refs<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
            match value {
                Value::Object(map) => {
                    if let Some(r) = map.get("$ref").and_then(Value::as_str) {
                        out.push(r);
                    }
                    for v in map.values() {
                        collect_refs(v, out);
                    }
                }
                Value::Array(items) => {
                    for v in items {
                        collect_refs(v, out);
                    }
                }
                _ => {}
            }
        }

        let registry = sample_registry();
        let spec = generate_openapi(&registry);

        assert_eq!(spec["openapi"], "3.1.0");
        assert_eq!(
            spec["jsonSchemaDialect"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        assert!(spec["info"]["title"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));
        assert!(spec["info"]["version"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        let components = spec["components"].as_object().unwrap();
        let schemas = components["schemas"].as_object().unwrap();
        assert!(!schemas.is_empty());
        assert!(components["securitySchemes"]["bearerAuth"].is_object());

        // 1. Every $ref anywhere in the OpenAPI document must resolve to an existing component schema.
        let mut refs = Vec::new();
        collect_refs(&spec, &mut refs);
        assert!(!refs.is_empty());
        for r in refs {
            let name = r.strip_prefix("#/components/schemas/").unwrap_or_else(|| {
                panic!("unexpected $ref target outside #/components/schemas/: {r}")
            });
            assert!(
                schemas.contains_key(name),
                "dangling OpenAPI $ref '{r}' has no matching component schema"
            );
        }

        let validate_schema_node = |label: &str, schema_node: &Value| {
            let wrapper = json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "components": spec["components"],
                "allOf": [schema_node]
            });
            jsonschema::meta::validate(&wrapper).unwrap_or_else(|error| {
                panic!("OpenAPI schema '{label}' failed Draft 2020-12 meta-schema: {error}")
            });
            jsonschema::draft202012::new(&wrapper).unwrap_or_else(|error| {
                panic!("OpenAPI schema '{label}' failed Draft 2020-12 compilation: {error}")
            });
        };

        // 2. Every component schema compiles under Draft 2020-12.
        for (name, schema_node) in schemas {
            validate_schema_node(&format!("components.schemas.{name}"), schema_node);
        }

        // 3. Every path template parameter is declared with `in: "path", required: true`,
        //    and every parameter/header/requestBody/response schema compiles cleanly.
        let http_methods = ["get", "post", "put", "patch", "delete", "head", "options"];
        let paths = spec["paths"].as_object().unwrap();
        assert!(!paths.is_empty());
        for (path_key, path_item) in paths {
            assert!(
                path_key.starts_with('/'),
                "OpenAPI path must start with '/': {path_key}"
            );
            let mut template_params: Vec<&str> = Vec::new();
            for segment in path_key.split('/') {
                if let Some(name) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                    template_params.push(name);
                }
            }
            let item_obj = path_item.as_object().unwrap();
            let item_params = item_obj
                .get("parameters")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            for method in http_methods {
                let Some(op) = item_obj.get(method).and_then(Value::as_object) else {
                    continue;
                };
                let mut params = item_params.clone();
                if let Some(op_params) = op.get("parameters").and_then(Value::as_array) {
                    params.extend(op_params.iter().cloned());
                }
                for required_param in &template_params {
                    let found = params.iter().any(|p| {
                        p["name"].as_str() == Some(*required_param)
                            && p["in"].as_str() == Some("path")
                            && p["required"].as_bool() == Some(true)
                    });
                    assert!(
                        found,
                        "OpenAPI operation {method} {path_key} is missing required path parameter '{required_param}'"
                    );
                }
                for param in &params {
                    if let Some(schema_node) = param.get("schema") {
                        validate_schema_node(
                            &format!("{method} {path_key} param {}", param["name"]),
                            schema_node,
                        );
                    }
                }
                if let Some(content) = op
                    .get("requestBody")
                    .and_then(|rb| rb.get("content"))
                    .and_then(Value::as_object)
                {
                    for (media, media_obj) in content {
                        if let Some(schema_node) = media_obj.get("schema") {
                            validate_schema_node(
                                &format!("{method} {path_key} requestBody[{media}]"),
                                schema_node,
                            );
                        }
                    }
                }
                let responses = op
                    .get("responses")
                    .and_then(Value::as_object)
                    .unwrap_or_else(|| {
                        panic!("OpenAPI operation {method} {path_key} missing responses")
                    });
                assert!(!responses.is_empty());
                for (status_key, resp_obj) in responses {
                    if let Some(headers) = resp_obj.get("headers").and_then(Value::as_object) {
                        for (h_name, h_obj) in headers {
                            if let Some(schema_node) = h_obj.get("schema") {
                                validate_schema_node(
                                    &format!("{method} {path_key} {status_key} header {h_name}"),
                                    schema_node,
                                );
                            }
                        }
                    }
                    if let Some(content) = resp_obj.get("content").and_then(Value::as_object) {
                        for (media, media_obj) in content {
                            if let Some(schema_node) = media_obj.get("schema") {
                                validate_schema_node(
                                    &format!("{method} {path_key} {status_key} response[{media}]"),
                                    schema_node,
                                );
                            }
                        }
                    }
                }
            }
        }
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
