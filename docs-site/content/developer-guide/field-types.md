+++
title = "Field types reference"
description = "Exhaustive reference of all 22 field types in contenttypes.yaml, their YAML options, validation rules, and stored JSON shapes."
weight = 2
+++

Seder provides **22 field types** validated identically across the Admin editor, REST API, GraphQL mutations, MCP dry-run validation, and YAML forms. Unknown YAML keys inside any field definition are rejected on startup.

## Common options

Every field accepts `type` plus a shared baseline of options:

| Option | Type | Default | Supported on | Description |
| --- | --- | --- | --- | --- |
| `type` | string | required | All fields | One of the 22 field type names below. |
| `required` | boolean | `false` | All fields | Rejects missing or blank values on save and publish. |
| `localized` | boolean | `false` | All fields | Stores per-locale overlay values when the content type uses `localisation.mode: fields`. |
| `searchable` | boolean | `false` | `text`, `textarea`, `richtext`, `slug`, `email`, `url` | Indexes the field into SQLite FTS5 / PostgreSQL `tsvector` for search and autocomplete. |
| `fallback` | string | unset | Scalar fields (`text`, `textarea`, `date`, `datetime`, `email`, `url`, `number`, `integer`, `boolean`, `select`) | Read-time fallback expression (field name or `{field}` pattern) used when a value is blank. |
| `default` | varies | unset | Scalar fields and `select` | Initial value applied when creating a new record. |
| `admin` | map | unset | All fields | Presentation options (`label`, `help`, `placement`, `tab`, `section`, `collapsible`, `collapsed`, `display`, `readonly`, `hidden`). See [Content modelling](@/developer-guide/content-modelling.md#admin-presentation-options-admin). |

---

## Text and identifiers

### `text`

Single-line plain text string.

| Option | Type | Description |
| --- | --- | --- |
| `max_length` | integer | Maximum Unicode character count. |
| `default` | string | Default text value. |
| `fallback` | string | Read-time fallback field or pattern. |
| `searchable` | boolean | Include in full-text search index. |

```yaml
title:
  type: text
  required: true
  max_length: 140
  searchable: true
  admin:
    label: Headline
    help: Keep under 140 characters for card layouts.
```

### `textarea`

Multi-line plain text string (no markup).

| Option | Type | Description |
| --- | --- | --- |
| `max_length` | integer | Maximum Unicode character count. |
| `default` | string | Default multi-line text. |
| `fallback` | string | Read-time fallback field or pattern. |
| `searchable` | boolean | Include in full-text search index. |

```yaml
summary:
  type: textarea
  max_length: 400
  searchable: true
```

### `slug`

URL-safe identifier automatically normalised to lowercase ASCII segments separated by hyphens. Slugs are enforced as **unique per content type, field, and locale**, and enable direct REST lookups (`GET /api/v1/content/{type}/by-slug/{slug}`).

| Option | Type | Description |
| --- | --- | --- |
| `uses` | string | Name of a sibling text field used to auto-generate the slug when left blank. |
| `max_length` | integer | Maximum character count. |
| `default` | string | Default slug string. |
| `searchable` | boolean | Include in full-text search index. |

```yaml
slug:
  type: slug
  required: true
  uses: title
  max_length: 120
```

### `email`

Single email address validated for syntactic well-formedness. Accepts `default`, `fallback`, and `searchable`.

```yaml
contact_email:
  type: email
  required: true
```

### `url`

Absolute HTTP or HTTPS web URL (`http://` or `https://`). Rejects `javascript:` and non-web schemes. Accepts `default`, `fallback`, and `searchable`.

```yaml
external_link:
  type: url
  admin:
    help: Include https:// at the start of the address.
```

---

## Numbers, dates, and booleans

### `integer`

Whole 64-bit signed integer (`i64`).

| Option | Type | Description |
| --- | --- | --- |
| `min` | integer | Minimum inclusive value. |
| `max` | integer | Maximum inclusive value. |
| `default` | integer | Default integer value. |
| `fallback` | string | Read-time fallback field or pattern. |

```yaml
reading_minutes:
  type: integer
  min: 1
  max: 180
  default: 5
```

### `number`

Floating-point decimal number (`f64`). Accepts `min`, `max`, `default`, and `fallback`.

```yaml
price_gbp:
  type: number
  min: 0
  max: 100000
```

### `boolean`

True/false toggle stored as JSON `true` or `false`. Accepts `default` and `fallback`.

```yaml
featured:
  type: boolean
  default: false
  admin:
    placement: sidebar
```

### `date`

Calendar date stored in ISO 8601 `YYYY-MM-DD` format. Accepts `default` and `fallback`.

```yaml
event_date:
  type: date
  required: true
```

### `datetime`

UTC timestamp stored in RFC 3339 format (for example `2026-12-16T14:30:00Z`) and edited via UTC date-time controls in Admin. Accepts `default` and `fallback`.

```yaml
doors_open_at:
  type: datetime
```

---

## Choices

### `select`

Closed list of named options. Stored as a single option key string (when `multiple: false`) or an ordered array of option key strings (when `multiple: true`).

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `options` | map (`key: Label`) | required | Ordered map of stored keys to human-readable labels. |
| `multiple` | boolean | `false` | Allows selecting multiple keys in order. |
| `limit` | integer | unset | Maximum number of selected keys when `multiple: true`. |
| `default` | string or list | unset | Default key (single) or list of keys (multiple). |
| `fallback` | string | unset | Read-time fallback field or pattern. |

```yaml
tone:
  type: select
  required: true
  default: editorial
  options:
    editorial: Editorial essay
    announcement: Product announcement
    guide: Technical guide

channels:
  type: select
  multiple: true
  limit: 3
  options:
    web: Website
    newsletter: Newsletter
    rss: RSS feed
```

---

## Structured and composite fields

### `set`

Fixed, named group of nested fields stored as a JSON object (`{ "street": "...", "city": "..." }`). Use `set` when a structure appears once per record.

| Option | Type | Description |
| --- | --- | --- |
| `fields` | map | Ordered map of nested field definitions. |

```yaml
address:
  type: set
  fields:
    line_1: {type: text, required: true, max_length: 120}
    city: {type: text, required: true, max_length: 80}
    postcode: {type: text, max_length: 20}
```

### `collection`

Ordered, repeatable list of structured items stored as a JSON array of objects (`[ { ... }, { ... } ]`).

| Option | Type | Description |
| --- | --- | --- |
| `fields` | map | Ordered map of fields inside each item. |
| `limit` | integer | Maximum number of items allowed. |
| `admin.display` | `table` | Optional: renders single-value items as a compact editable grid instead of stacked cards. |

```yaml
specifications:
  type: collection
  limit: 20
  admin:
    display: table
  fields:
    metric: {type: text, required: true, max_length: 60}
    value: {type: text, required: true, max_length: 120}
```

### `block`

Ordered, polymorphic sequence of typed blocks stored as a JSON array of tagged objects (`[ { "type": "quote", "data": { ... } } ]`). Each variant in `blocks:` is either an **inline field group** (`fields:`) or a **reference to a reusable component** (`component:`).

| Option | Type | Description |
| --- | --- | --- |
| `blocks` | map | Ordered map of variant keys to `{ fields: ... }` or `{ component: <component_key> }`. |
| `limit` | integer | Maximum number of blocks allowed. |

```yaml
sections:
  type: block
  limit: 12
  blocks:
    prose:
      fields:
        heading: {type: text, max_length: 120}
        body: {type: richtext, required: true}
    quote:
      fields:
        text: {type: textarea, required: true, max_length: 600}
        attribution: {type: text, max_length: 120}
    shared_callout:
      component: callout
```

---

## Rich content and tables

### `richtext`

Structured ProseMirror JSON document (never raw arbitrary HTML). Stored as a validated AST so consuming frontends can render it safely in React, Astro, Svelte, Vue, or native apps.

Supported nodes and marks:

- Paragraphs, headings, blockquotes, horizontal rules, ordered and unordered lists.
- Inline marks: bold, italic, code, and validated links (`http://`, `https://`, `mailto:`, relative paths).
- Library images referencing `media` IDs with per-use alternative text and captions.
- Structured tables with merged cells (`colspan` / `rowspan`) and header rows/columns.
- Click-to-load embeds for allowlisted video providers, social posts (including Mastodon oEmbed allowlist), and interactive maps.

Accepts `required`, `localized`, `searchable` (flattened plain text is indexed automatically), and `admin`.

```yaml
body:
  type: richtext
  required: true
  searchable: true
```

### `table`

Standalone structured table using the same validated cell and merge model as `richtext` tables, with explicit per-field bounds.

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `cells` | list of `text` \| `link` \| `image` | `[text, link]` | Allowed content kinds inside table cells. |
| `header` | `none` \| `row` \| `column` \| `both` | `row` | Which edges render as semantic header cells. |
| `max_rows` | integer | built-in limit | Maximum row count. |
| `max_columns` | integer | built-in limit | Maximum column count. |
| `caption` | boolean | `false` | Enables an optional table caption. |

```yaml
pricing_matrix:
  type: table
  cells: [text, link]
  header: row
  max_rows: 15
  max_columns: 5
  caption: true
```

---

## Relations and taxonomies

### `relation`

Typed link to one or more records in another collection, singleton, taxonomy, or component. Stored as a record ID string (`multiple: false`) or an ordered array of record ID strings (`multiple: true`).

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `to` | string | required | Key of the target content type. |
| `multiple` | boolean | `false` | Allows linking multiple records in an explicit order. |
| `filter` | map | `{}` | Optional scalar field filter restricting which target records are eligible (checked on save, publish, and scheduled release). |

- **Deletion protection:** Seder refuses to delete a target record while any active draft or published snapshot still references it.
- **Inline creation:** in the Admin editor, editors can create or edit related records inside an inline drawer without leaving the current document.

```yaml
author:
  type: relation
  to: authors
  required: true
  filter:
    active: true

related_articles:
  type: relation
  to: articles
  multiple: true
```

---

## Media and external embeds

### `image`

Reference to one or more records in the built-in `media` collection whose uploaded file is a verified image. Stored as a media record ID (or ordered array of IDs with `multiple: true`).

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `multiple` | boolean | `false` | Allows attaching an ordered gallery of images. |
| `limit` | integer | unset | Maximum number of images when `multiple: true`. |

Images automatically expose focal-point coordinates and cropped derivatives served by embedded Murklet (`/media/{id}/{preset}.webp`). See [Media and Murklet image processing](@/developer-guide/media-and-murklet.md) for built-in presets and custom `MEDIA_PRESETS` configuration.

```yaml
cover_image:
  type: image
  admin:
    placement: sidebar

gallery:
  type: image
  multiple: true
  limit: 12
```

### `file`

Reference to any record in the built-in `media` collection (PDFs, documents, audio, archives, or images). Shares the same `multiple` and `limit` options as `image`.

```yaml
brochure_pdf:
  type: file
  admin:
    label: Downloadable brochure
```

### `video`

Allowlisted external video link (such as YouTube, Vimeo, or Dailymotion) normalised on save with bounded oEmbed metadata (provider, canonical URL, title, thumbnail). Rejects unknown providers and raw embed HTML.

```yaml
intro_video:
  type: video
```

### `location`

Geographic location storing latitude, longitude, optional label/address, and an escaped OpenStreetMap link. In the Admin editor, editors can search addresses via Photon geocoding or enter coordinates directly.

```yaml
venue:
  type: location
  admin:
    label: Event venue
```

---

## Integration data

### `json`

Bounded JSON payload intended for external integrations, sync metadata, or structured machine data that does not warrant bespoke editorial inputs.

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `shape` | `object` \| `array` \| `any` | `object` | Required top-level JSON value shape. |
| `write` | `api` \| `all` | `api` | `api`: only API clients may write values (the Admin editor shows a read-only preview and preserves stored data). `all`: both API clients and Admin editors may edit the JSON. |
| `max_bytes` | integer | `16384` (16 KiB) | Maximum serialised byte size (hard cap: `65536` / 64 KiB). |
| `max_depth` | integer | `6` | Maximum nesting depth (hard cap: `8`). |

```yaml
external_sync:
  type: json
  shape: object
  write: api
  max_bytes: 8192
  max_depth: 4
```

{% notice() %}
Because `json` fields are untyped, prefer `set`, `collection`, or `block` whenever editors need guided inputs and per-field validation.
{% end %}
