+++
title = "Field types"
description = "Reference for all 23 field types: their options, validation rules, stored JSON shape, editor behaviour and API representation."
weight = 3
+++

Seder has 23 field types. Each one defines how a value is validated, how it is stored
as JSON, how the editor presents it, and what the REST, GraphQL and MCP interfaces
return. The same validator runs everywhere, so a value that the editor accepts is a
value the API accepts.

Every field is declared under `fields:` of a record type, and takes a `type` key.
Unknown keys fail startup.

## Common options

These options apply to most field types. The table says where each one is accepted.

| Option | Type | Default | Accepted on | Meaning |
| --- | --- | --- | --- | --- |
| `type` | string | required | all | One of the 23 type names. |
| `required` | boolean | `false` | all | The field must have a value. See [Required](#required). |
| `localized` | boolean | `false` | all | Stores a separate value per locale in `fields` localisation mode. |
| `searchable` | boolean | `false` | `text`, `textarea`, `richtext`, `slug`, `email`, `url` | Adds the value to the full-text index. |
| `default` | varies | unset | `text`, `textarea`, `slug`, `date`, `datetime`, `email`, `url`, `number`, `integer`, `boolean`, `select` | Value for new records. The default is validated against the field's own rules at startup. |
| `fallback` | string | unset | `text`, `textarea`, `date`, `datetime`, `email`, `url`, `number`, `integer`, `boolean`, `select` | Read-time fallback, see [Fallback](#fallback). |
| `admin` | map | unset | all | Editor presentation, see [Admin options](#admin-options). |

### Required

`required: true` rejects a missing value (the key is absent, or `null`) on save and
on publish. A field that declares a `fallback` is never required, because a blank
value is read from the fallback instead.

A text value made only of spaces or other whitespace counts as missing for `required`,
on save, on publish and in form submissions. Optional fields may hold it.

### Fallback

A `fallback` names another field, or a `{field}` pattern, that Seder reads when this
field is blank. Seder does not copy the value into storage, so the editor's value
always wins when it is set. Fallbacks apply only to top-level fields.

```yaml
fields:
  headline: {type: text, required: true}
  short_title: {type: text, fallback: headline}
```

### Admin options

The `admin` map changes how the editor shows a field. It never changes what is stored.

| Key | Type | Meaning |
| --- | --- | --- |
| `label` | string | Label above the control. Defaults to the key. |
| `help` | string | Guidance below the control. At most 500 characters. |
| `placement` | `main` or `sidebar` | `sidebar` moves the field into the publishing column. Top-level only. |
| `tab` | string | Groups the field under a tab (or a top-level section with `layout: sections`). |
| `section` | string | Groups the field inside a tab. |
| `collapsible` | boolean | Renders the section as a disclosure. Requires `section`. |
| `collapsed` | boolean | Starts the section closed. Implies `collapsible`. Requires `section`. |
| `display` | `table` | On `collection` only: shows single-value items as a grid. |
| `readonly` | boolean | Shows the value without a control. The stored value is kept. Top-level only. |
| `hidden` | boolean | Leaves the field out of the editor. The stored value is kept. Top-level only. |

`hidden` and `readonly` cannot be set together. `display: table` requires every item
field to be single-value.

## Text and identifiers

### `text`

A single line of plain text, measured in Unicode characters.

| Option | Meaning |
| --- | --- |
| `max_length` | Maximum characters. |
| `default` | Initial value. |
| `fallback`, `searchable`, `required`, `localized`, `admin` | Common options. |

Stored as a JSON string.

```yaml
title: {type: text, required: true, max_length: 140, searchable: true}
```

### `textarea`

Several lines of plain text. No markup. Same options as `text`.

Stored as a JSON string.

### `slug`

A URL segment in canonical form: lowercase ASCII letters, digits and hyphens. Slugs
are unique per record type and per locale, and they drive
`GET /api/v1/content/{type}/by-slug/{slug}`. A slug that a published record had before keeps
leading to it, see [Former slugs](@/developer-guide/rest-api.md#former-slugs).

| Option | Meaning |
| --- | --- |
| `uses` | A top-level `text` or `textarea` field to derive the slug from when the editor leaves it blank. Cannot be combined with `default`. |
| `default` | A fixed canonical slug. Must be valid and within `max_length`. |
| `max_length` | Maximum characters. |
| `searchable`, `required`, `localized`, `admin` | Common options. |

Stored as a JSON string.

```yaml
slug: {type: slug, uses: title, max_length: 120}
```

### `email`

One e-mail address, checked for a valid syntax. Accepts `default`, `fallback` and
`searchable`.

Stored as a JSON string. The default must be a valid address.

### `url`

An absolute `http` or `https` URL. Other schemes, including `javascript:`, are rejected.
Accepts `default`, `fallback` and `searchable`.

Stored as a JSON string. The default must be an absolute `http` or `https` URL.

## Numbers, dates and booleans

### `integer`

A whole number, 64-bit signed.

| Option | Meaning |
| --- | --- |
| `min`, `max` | Inclusive bounds. |
| `default` | Initial value, within the bounds. |

Stored as a JSON number.

### `number`

A decimal number. Values must be finite. `min` and `max` must be consistent with each
other and with `default`.

| Option | Meaning |
| --- | --- |
| `min`, `max` | Inclusive bounds. |
| `default` | Initial value, within the bounds. |

Stored as a JSON number.

### `boolean`

`true` or `false`.

| Option | Meaning |
| --- | --- |
| `default` | `true` or `false`. |

Stored as a JSON boolean.

### `date`

A calendar date.

Stored as a string in `YYYY-MM-DD` form. The default must be a valid date in that form.

Set `precision` to record only a month or a year:

| `precision` | Stored as | Editor control |
| --- | --- | --- |
| `day` (default) | `2027-05-14` | Date picker |
| `month` | `2027-05` | Month picker; a text box in browsers without one, such as Safari and Firefox on desktop |
| `year` | `2027` | Text box for four digits |

```yaml
season: { type: date, precision: month }
```

A value must have exactly the form of its field, also in range predicates and in content files,
where a year needs quotes (`"2027"`). Changing the precision of a field that has values needs a
migration.

For a period, use two fields and name the start on the end. `not_before` refuses an end before
its start; either may be left empty.

```yaml
starts_on: { type: date, required: true }
ends_on: { type: date, not_before: starts_on }
```

The named field must be declared earlier, be of the same type and precision, and neither may be
localised.
The same option works between two `datetime` fields.

### `datetime`

An instant in time, in UTC.

Stored as an RFC 3339 string, for example `2026-12-16T14:30:00Z`. The editor uses UTC
controls unless the field sets `timezone`:

```yaml
starts_at: { type: datetime, timezone: Europe/Warsaw }
```

The editor then shows and accepts local time in that zone, including summer time, and the
value is still stored and served in UTC. A time that a clock change skips is refused. A time
that happens twice means the earlier one; an editor who needs the later one can enter it with
an offset, such as `2027-10-31T01:30:00Z`. The zone rules are compiled into Seder, so they
change only with an upgrade. Record lists, publication schedules and the APIs keep UTC.

## Choices

### `select`

A closed list of options. Each option has a stored key and a label.

| Option | Meaning |
| --- | --- |
| `options` | Required. Map of stored key to label. Keys are non-empty. |
| `multiple` | `true` allows several keys, kept in the order chosen. |
| `limit` | Maximum selections. Needs `multiple: true`. From 1 to 100. |
| `default` | A key, or a list of keys when `multiple: true`. Must match an option. |
| `fallback` | Common option. |

Stored as a key string, or as an array of key strings when `multiple: true`. A value
outside `options` is rejected.

```yaml
tone:
  type: select
  required: true
  default: editorial
  options:
    editorial: Editorial essay
    announcement: Product announcement
channels:
  type: select
  multiple: true
  limit: 3
  options:
    web: Web
    email: E-mail
```

## Structured fields

### `set`

A fixed group of named fields, stored as one object. It does not repeat.

| Option | Meaning |
| --- | --- |
| `fields` | Required. Ordered map of nested field definitions. |

Stored as a JSON object. Nested fields may not be `block` fields. Nesting is limited to
four levels.

```yaml
address:
  type: set
  fields:
    street: {type: text, max_length: 120}
    city: {type: text, required: true}
```

### `collection`

A repeatable list of items. Each item has the same sub-fields.

| Option | Meaning |
| --- | --- |
| `fields` | Required. Ordered map of sub-fields. |
| `limit` | Maximum items. From 1 to 100. |
| `admin.display` | `table` shows single-value items as a grid. |

Stored as a JSON array of objects. A collection cannot contain another collection.

```yaml
speakers:
  type: collection
  limit: 10
  fields:
    name: {type: text, required: true}
    role: {type: text}
```

### `block`

A list of heterogeneous entries. Each entry picks one variant. Blocks are described in
full in [Content modelling](@/developer-guide/content-modelling.md#blocks).

| Option | Meaning |
| --- | --- |
| `blocks` | Required. Map of variant key to `fields:` or `component:`. |
| `limit` | Maximum entries. From 1 to 100. |

Stored as a JSON array. Each entry is one of:

```json
{ "type": "prose", "data": { "body": { "type": "doc", "content": [] } } }
{ "type": "callout", "ref": "c819efc284a77b319683362ef19fa3bb" }
```

`data` holds the variant's fields. `ref` holds the ID of a component record.

A `block` field can only sit at the root of a record type.

## Rich content

### `richtext`

Structured rich text, edited in ProseMirror. It supports headings, lists, quotes,
links, emphasis, images, tables, cards of other records and embeds. Its content is a validated document tree,
not HTML. See [Rich text, tables and embeds](@/developer-guide/rich-text-and-embeds.md)
for the exact node and mark list.

| Option | Meaning |
| --- | --- |
| `records` | Types whose records editors may place as [cards](@/developer-guide/rich-text-and-embeds.md#record-cards). Without it, cards are refused. |
| `searchable` | Adds the flattened text to the search index. |
| `required`, `localized`, `admin` | Common options. |

Stored as a JSON object with `"type": "doc"`. Public responses return the tree.
Your frontend renders it.

### `table`

A grid of cells with optional header, caption and per-cell content.

| Option | Default | Meaning |
| --- | --- | --- |
| `cells` | `[text, link]` | Allowed cell content: `text`, `link`, `image`. |
| `header` | `row` | `none`, `row`, `column` or `both`. |
| `max_rows` | 100 | Maximum rows. |
| `max_columns` | 20 | Maximum columns. |
| `caption` | `false` | Allows a caption. |

Stored as a table node. `GraphQL` exposes a `tableGrid` query that expands merged cells
into a rectangular grid.

## Relations

### `relation`

A reference to a record of another type.

| Option | Meaning |
| --- | --- |
| `to` | Required. Key of the target type. It must be declared. |
| `multiple` | `true` allows several references, kept in order. |
| `filter` | Map of scalar field to value. Only matching records can be chosen. Checked on save, on publish and on scheduled release. |

Stored as a record ID string, or as an array of IDs when `multiple: true`. Deleting a
referenced record is blocked until the reference is removed.

```yaml
author:
  type: relation
  to: people
  filter: {role: author}
```

## Media

File uploads are records of the built-in `media` type. The fields below store
references to them. See [Media and Murklet](@/developer-guide/media-and-murklet.md).

### `file`

A reference to a media item: any format Seder accepts (see
[Media and Murklet](@/developer-guide/media-and-murklet.md#accepted-formats)).

| Option | Meaning |
| --- | --- |
| `multiple` | Allows several files, kept in order. |
| `limit` | Maximum files when `multiple: true`. From 1 to 100. |
| `accept` | List of format names the field takes, for example `[pdf, docx]`. Omit it to take any format. |
| `folder` | Logical media folder, for example `pages/covers`. Uploads through this field are filed there, and the picker offers only media from that folder. |

Format names are the file extensions: `jpg`, `png`, `gif`, `webp`, `avif`, `svg`, `pdf`,
`docx`, `xlsx`, `pptx`, `csv`, `txt`. An unknown name, or an empty list, is a schema
error. A record that references a file outside `accept` is refused on save, with a
message that names the accepted formats.

Stored as a media ID string, or an array of IDs. Resolved reads return an asset object.

```yaml
handout:
  type: file
  accept: [pdf, docx]
  folder: pages/handouts
```

### `image`

A reference to a raster or SVG image. Options and storage are as for `file`, except
that `accept` lists image formats only (`jpg`, `png`, `gif`, `webp`, `avif`, `svg`).

`file` and `image` stay separate types. An `image` field always requires an image, even
without `accept`.

Use `image` for pictures so that editors see the image picker, and so that focal
points and presets apply.

## Integration fields

### `video`

A link to a video from a supported provider. The editor fetches the provider's oEmbed
data and stores it.

Supported providers: **YouTube**, **Vimeo** and **Dailymotion**.

Stored as an object with these keys: `provider`, `url`, `id`, `hash`, `title`,
`author`, `thumbnail`, `width`, `height`, `caption`. `provider` is one of `youtube`,
`vimeo` or `dailymotion`. Unknown keys are rejected.

### `location`

A geographic point, with optional label and address. The editor can search by
address through the geocoder configured in `PHOTON_URL`.

Stored as an object:

```json
{ "lat": 54.3520, "lng": 18.6466, "label": "Harbour", "address": "Długa 46, Gdańsk", "map_url": "https://www.openstreetmap.org/?mlat=54.3520&mlon=18.6466" }
```

| Key | Rule |
| --- | --- |
| `lat` | Finite, between -90 and 90. Required. |
| `lng` | Finite, between -180 and 180. Required. |
| `label` | At most 200 characters. |
| `address` | At most 500 characters. |
| `map_url` | `https` only, and only from OpenStreetMap, Google Maps or Apple Maps. |

Unknown keys are rejected. When `map_url` is blank, Seder links to OpenStreetMap at the
given coordinates.

### `json`

A bounded JSON value for integrations. Use it for data that a system other than the
editor writes, such as an external identifier or a payload.

| Option | Default | Limit | Meaning |
| --- | --- | --- | --- |
| `shape` | `object` | | `object`, `array` or `any`. |
| `write` | `api` | | `api`: only API clients write it, the editor shows it read-only. `all`: the editor may write it too. |
| `max_bytes` | 16 384 | 65 536 | Largest serialised size. |
| `max_depth` | 6 | 8 | Deepest nesting. |

Stored as the JSON value itself. A value that breaks the shape, size or depth rules is
rejected. With `write: api`, saving from the editor keeps the stored value unchanged.

### `menu`

A navigation menu: a tree of links and headings. [Navigation menus](@/developer-guide/navigation-menus.md)
shows a whole example, the finished tree in the API and how to render it.

| Option | Default | Limit | Meaning |
| --- | --- | --- | --- |
| `records` | none | | Types whose records an item may link to. Without it, items hold addresses and headings only. |
| `max_depth` | 3 | 5 | Levels of items. |

Only at the top level of a record type, and never `localized`: each label carries its own
languages. Stored as a list of items. Each item takes these keys, and unknown keys are rejected:

| Key | Rule |
| --- | --- |
| `label` | A text of at most 200 characters, or an object with a text for each language. Required in the default language, unless the item links to a record and has no items below it. |
| `record` | `type` and `id` of an existing record of a listed type. Not together with `url`. |
| `url` | An `http`, `https`, `mailto` or `tel` address, a path such as `/contact`, or a fragment such as `#prices`. |
| `new_tab` | `true` or `false`, only on a link. |
| `locales` | `only` or `except` with a list of configured languages, never both. |
| `children` | The items below, in the same shape. |

An item with neither `record` nor `url` is a heading. A menu holds at most 200 items.

## Stored value summary

| Type | JSON value | Multiple form |
| --- | --- | --- |
| `text`, `textarea`, `slug`, `email`, `url` | string | |
| `richtext` | document object | |
| `table` | table object | |
| `integer`, `number` | number | |
| `boolean` | boolean | |
| `date` | `YYYY-MM-DD`, `YYYY-MM` or `YYYY` string | |
| `datetime` | RFC 3339 UTC string | |
| `select` | key string | array of key strings |
| `set` | object | |
| `collection` | array of objects | |
| `block` | array of entries | |
| `relation` | record ID string | array of IDs |
| `file`, `image` | media ID string | array of IDs |
| `video` | object | |
| `location` | object | |
| `json` | any JSON value | |
| `menu` | array of items | |

## Validation summary

Every field is checked on save. Publishing repeats the checks and also enforces
`required`. A scheduled publication checks the same rules before it runs, and records
an error if the content no longer passes.

The error format is described in [Errors](@/reference/errors.md).
