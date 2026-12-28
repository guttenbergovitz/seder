# `contenttypes.yaml` current grammar

**Status:** This documents the grammar currently deserialised by `crates/schema`.
It is a prototype contract, not the full target grammar in the product charter.
The root [example file](../../contenttypes.yaml) uses this grammar.

## Splitting a schema into files

The file configured by `SCHEMA_PATH` can import other YAML files. For
example, a project may arrange its schema like this:

```text
config/
  schema.yaml
  collections/
    articles.yaml
  taxonomies/
    topics.yaml
```

The entry file `config/schema.yaml` selects the files to load:

```yaml
imports:
  - collections/articles.yaml
  - taxonomies/topics.yaml
```

`config/collections/articles.yaml` declares a collection that references
the vocabulary in the other file:

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    taxonomies: [topics]
    fields:
      title: {type: text, required: true}
```

`config/taxonomies/topics.yaml` declares that vocabulary:

```yaml
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    fields:
      name: {type: text, required: true}
```

Run `SCHEMA_PATH=./config/schema.yaml cargo run --locked -p api -- schema-plan`
to check the complete schema against stored content before starting. Set the
same `SCHEMA_PATH` when starting the API. A single YAML file without imports
remains supported.

Each imported file uses the same top-level `collections`, `singletons`,
`taxonomies` and `components` sections and may declare its own imports.
Each import is relative to the file containing it, so a nested file can use
`../taxonomies/topics.yaml`. Imports are processed in listed order before
the importing file's own definitions. Referenced types can be defined in any
imported file. Cycles, repeated files, duplicate definitions within a section
and missing files are reported as errors.

The development editor lists the files in the composed schema. It validates
the whole model before saving one selected file. See the
[editor workflow](configuration.md#edit-the-development-schema) and
[ADR 0064](../adr/0064-modular-schema-files.md).

## Singletons and project settings

Define a singleton for a fieldable document that has at most one record:

```yaml
singletons:
  project_settings:
    name: Project settings
    singular_name: Project settings
    fields:
      name: {type: text, required: true}
      logo: {type: image}
      contact_email: {type: email}
```

The admin sidebar opens its form under Settings. Editors save a draft and
publish it using the regular publication controls. Query the published
record with [`getSingleton`](graphql-api.md#published-singleton).
Singletons currently have one record across all locales and creation does not
accept locale or base-record metadata. The server refuses to load a schema
when a singleton type already has multiple records. Resolve duplicates before
retrying. See [ADR 0065](../adr/0065-singleton-records.md).

## Loading and registry

The API composes the YAML files before parsing them into `schema::Registry`.
Unknown fields are
rejected by `deny_unknown_fields` on registry, record type and field enums.
Top-level `collections`, `singletons`, `taxonomies`, `components` and `sources` maps
default to empty.
Their keys and field order are retained in `IndexMap` values.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
        max_length: 180
        default: Untitled
      views:
        type: integer
        min: 0
        max: 1000000
        default: 0
      featured:
        type: boolean
        default: false
      author:
        type: relation
        to: authors
        multiple: false
      metadata:
        type: set
        fields:
          source:
            type: text
      sections:
        type: collection
        limit: 12
        fields:
          heading:
            type: text
            required: true
          featured:
            type: boolean
    taxonomies: []
    versioning: false
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true}
```

`name`, `singular_name` and `fields` are required for each record type.
`taxonomies` defaults to an empty list and `versioning` to `false`.

`label` is optional and names records in admin reference pickers
([ADR 0042](../adr/0042-record-labels-and-reference-pickers.md)). Give a
field name, such as `label: title`, or a pattern, such as
`label: "{title} – {label}"`. Placeholders must name top-level text,
textarea, slug, date, datetime, email, URL, number, integer or
single-select fields; selects show their option labels. Literal braces are
not supported. Without `label`, a `title` or `name` value is used, then the
record ID.
Collection, singleton and taxonomy entries currently use the same
`RecordType`. Component entries use the same structure and require a key
that is unique across all four maps.

## External sources

`sources` declares other systems whose items are copied into collections
([ADR 0102](../adr/0102-external-sources.md)). It is a map from a source name to:

| Key | Meaning |
|---|---|
| `type` | Collection that receives the items; required. One source per collection. |
| `url` | Address of the list; required. |
| `every` | Period such as `10m`, `24h` or `7d`; required. |
| `map` | Seder field to path in an item; required, and must include `id`. |
| `items`, `next` | Paths of the list and of the next page's address in a response. |
| `auth` | `bearer`, `header`, `query`, `basic` or `oauth2`, with `${NAME}` credentials only. `oauth2` takes `token_url`, `client_id`, `client_secret` and, if the server requires them, `username` with `password`, and `scope`. |
| `notify` | Email addresses told about withdrawals and failures. |
| `mode` | `sync`, the default and only mode. |

Mapped fields are read-only for every role. `examples/external-source/` holds a
working file.

## Vocabularies

Declare each vocabulary under `taxonomies` with its own field definitions.
Editors create and publish terms under **Vocabularies** in the admin.
A content type can name the vocabularies it uses through its `taxonomies`
list.

```yaml
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    label: name
    fields:
      name: {type: text, required: true}
      description: {type: textarea}
```

Choose keys distinct from other record types and the built-in admin routes.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    taxonomies: [topics]
    fields:
      title: {type: text, required: true}
```

This supplies an optional `topics` field under **Classification**. It stores
an ordered list of term IDs and uses the existing record picker. To pick
a single topic or configure the editor label or placement, declare a
`topics` field explicitly as a relation to `topics`. Explicit fields retain
their own validation and editor metadata. Ordinary relations still work
when an assignment needs a different field name. See
[ADR 0061](../adr/0061-taxonomy-assignments-as-relations.md).

Vocabularies are flat by default. To add an optional parent term, set
`hierarchical: true` on that vocabulary:

```yaml
taxonomies:
  regions:
    name: Regions
    singular_name: Region
    hierarchical: true
    fields:
      name: {type: text, required: true}
      description: {type: textarea}
```

Seder adds a `parent` picker for terms in the same vocabulary. An omitted or
null parent makes the term a root. To customise the label or placement,
declare `parent` explicitly as an optional single relation to the same
vocabulary. For example, `parent: {type: relation, to: regions}`.

The editor and GraphQL reject a parent that would create a cycle through
draft, published or pending scheduled revisions. When moving a branch,
clear and publish any old parent link that would conflict with the new one.
Startup and the schema dry run reject existing cycles when hierarchy is
enabled. See
[ADR 0060](../adr/0060-optional-vocabulary-hierarchy.md).

## Editor placement

Top-level fields can set `admin.placement` to `main` or `sidebar`.
Main fields can also set `admin.tab`. Fields without a tab appear in Content.
Tabs appear in the order each first occurs in the field definitions.
Sidebar fields appear under Publishing. Nested fields stay with their parent.

```yaml
fields:
  title:
    type: text
    required: true
  summary:
    type: textarea
    admin:
      tab: Metadata
  publication_date:
    type: date
    admin:
      placement: sidebar
```

Placement is presentation metadata. The fields retain their existing paths in
stored records and the API.

The `admin` block also sets editor text and visibility
([ADR 0054](../adr/0054-field-labels-help-and-editor-visibility.md)):

| Key | Fields | Behaviour |
| --- | --- | --- |
| `label` | any | Editor label, 1 to 100 characters. Defaults to the key with underscores as spaces and a capital first letter. |
| `help` | any | Plain-text guidance, up to 500 characters, shown below the control and linked with `aria-describedby`. |
| `hidden` | top-level | The editor does not show the field. |
| `readonly` | top-level | The editor shows the value as text without a control. |

The editor never submits hidden or read-only fields: saving keeps the
stored value, and a new record leaves the field absent so `default` and
`fallback` apply. Give a required hidden or read-only field a `default` or
`fallback`, or new records cannot be saved from the editor. GraphQL writes
are unaffected; these keys are not access control. `hidden` and `readonly`
cannot be combined.

```yaml
fields:
  import_ref:
    type: text
    admin: {label: Import reference, help: Set by the nightly import., readonly: true}
  sync_token: {type: text, admin: {hidden: true}}
```

A `collection` can set `admin: {display: table}` to edit its items as grid
rows, one column per field, with the same add, remove and move controls.
Every nested field must hold a single value: `text`, `textarea`, `slug`,
`date`, `datetime`, `email`, `url`, `number`, `integer`, `boolean`, a
single `select` or a single `relation`. The stored value and the API are
unchanged, and narrow editors fall back to the card layout
([ADR 0053](../adr/0053-tables-in-rich-text-and-the-table-field.md)).

```yaml
fields:
  stops:
    type: collection
    admin: {display: table}
    fields:
      port: {type: text, required: true}
      minutes: {type: integer, min: 0}
```

## Read-time field fallbacks

A top-level scalar field can declare `fallback` alongside `type`. A named
source copies its value, while a pattern uses the same `{field}` syntax as
record labels. A pattern needs each of its sources to resolve. Fallbacks
can depend on other fallback fields. The registry rejects cycles, unknown
sources, nested fallbacks and fallbacks on multi-selects. Slugs keep
`uses` for write-time generation.

```yaml
fields:
  title: {type: text, required: true}
  summary: {type: textarea}
  share_title: {type: text, fallback: "{title} | Field notes"}
  share_description: {type: textarea, fallback: summary}
  heading: {type: text, fallback: label}
  display_date: {type: date, fallback: first_published_at}
```

`label` uses the resolved record label. `first_published_at` is available
after first publication. It returns UTC as an RFC 3339 timestamp, or just
the date for a date field. A fallback must satisfy its destination's type,
bounds and format. If the source cannot supply a valid value, the
configured static `default` is used when available.

An absent, null or whitespace-only override is omitted on save. A field
declared with a fallback can be left blank even if its source is unavailable
in a draft. Explicit values are validated as usual. The editor shows
inherited values without filling the override input.

## SEO preset

Set `seo: true` on a record type to enable its SEO tab. The preset reserves
the top-level `seo` field and exposes the resolved object in the API and
default theme. A type that declares its own field named `seo` must keep the
preset disabled.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
    fields:
      title: {type: text, required: true}
      summary: {type: textarea}
      body: {type: richtext}
```

A map enables the preset and names alternative sources. For example,
`seo: {title: "{title} | Field notes", description: intro, noindex: private}`
uses the corresponding declared fields. Textual settings support the
record-label pattern syntax. A description can also name a rich-text field.
`noindex` and `nofollow` sources must name boolean fields.

The preset derives the title from the record label, the description from
`summary` or the first non-empty rich-text paragraph, and the canonical
address from the public record path. The default search description is
shortened to 160 characters at a word boundary when possible. Social title
and description follow the effective SEO title and description. The
indexing defaults are both false.

Override any value in the editor or in the `seo` object on a GraphQL write.
Text overrides are trimmed. A blank field or the **Use default** indexing
option restores inheritance.
Explicit canonical overrides accept an absolute HTTP or HTTPS URL or a
root-relative path without a fragment. A record without an ID has no
automatic canonical path. Social images follow the media library.

## Supported field variants

All field variants accept `required`, defaulting to `false`.

| `type` | Additional keys | Value validation |
| --- | --- | --- |
| `text` | `max_length: integer?`, `default: string?` | JSON string; checks `max_length` when present. |
| `textarea` | `max_length: integer?`, `default: string?` | JSON string; checks `max_length` by Unicode scalar value count and renders a multiline editor. |
| `richtext` | `records: [type]?` | ProseMirror JSON document ([ADR 0041](../adr/0041-text-only-rich-text.md)): paragraphs, headings 2 to 4, bulleted and numbered lists, quotations, images from the media library ([ADR 0051](../adr/0051-images-in-rich-text.md)), tables ([ADR 0053](../adr/0053-tables-in-rich-text-and-the-table-field.md)), embeds of videos, posts and maps ([ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md)), cards of records whose type is listed in `records` ([ADR 0103](../adr/0103-record-cards-in-rich-text.md)), line breaks and text with bold, italic or link marks. Rejects other nodes, marks, attributes and link targets. An `embed` node's `attrs` is a `video` value, a post `{provider: x|bluesky, url, author?, text?, caption?}` with the canonical post link, or a map `{provider: google|openstreetmap, url, caption?}`; other keys and links are rejected. A `table` holds `tableRow` nodes of `tableCell` or `tableHeader` cells, each with paragraphs and images; `attrs.caption` is optional (up to 500 characters) and cells accept `colspan` (1 to 20) and `rowspan` (1 to 100) to merge cells, and cells must not overlap or extend past the last row. Every row must cover the same number of columns: 1 to 20 columns and 1 to 100 rows. A `record` node's `attrs` are `type` and `id`. Limits: depth 16, 2,048 nodes, 50 record cards, 100,000 Unicode scalar values of text. The admin offers a Tiptap editor and falls back to a JSON textarea without scripts. |
| `select` | `options: map<string, string>`, `multiple: boolean?`, `limit: integer?`, `default: string or array?` | A declared option key as a JSON string or, with `multiple: true`, an ordered array of unique declared keys. The map values supply editor labels. |
| `slug` | `max_length: integer?`, `default: string?`, `uses: string?` | JSON string of lowercase ASCII letters and digits separated by single hyphens. The length limit applies after normalisation. |
| `date` | `default: string?`, `not_before: string?`, `precision: day\|month\|year` | JSON string containing a calendar date in strict `YYYY-MM-DD` form, or `YYYY-MM` or `YYYY` with `precision: month` or `year`. `not_before` names an earlier field of the same type that this value must not precede ([ADR 0099](../adr/0099-dates-for-events.md)). |
| `datetime` | `default: string?`, `not_before: string?`, `timezone: string?` | RFC 3339 JSON string with an explicit offset. Writes and defaults are stored in UTC with a `Z` suffix. The admin edits datetimes in UTC, or in the field's `timezone` ([ADR 0099](../adr/0099-dates-for-events.md)). |
| `email` | `default: string?` | One email address with an ASCII dot-atom local part and a DNS-style domain, including internationalised domains. |
| `url` | `default: string?` | An absolute HTTP or HTTPS URL with a host. Internationalised domains and Unicode paths are supported. |
| `number` | `min: number?`, `max: number?`, `default: number?` | Finite JSON number, including integers and fractions. Bounds are inclusive and use binary floating-point comparisons. |
| `integer` | `min: integer?`, `max: integer?`, `default: integer?` | JSON signed 64-bit integer and configured bounds. |
| `boolean` | `default: boolean?` | JSON boolean. |
| `set` | `fields: map<string, field>` | JSON object; rejects unknown nested keys and validates nested fields. |
| `collection` | `fields: map<string, field>`, `limit: integer?` | Ordered array of JSON objects; rejects unknown fields in each entry, validates nested values and enforces the configured limit. When omitted, the limit is 100. |
| `block` | `blocks: map<string, variant>`, `limit: integer?` | Ordered array of entries with a declared `type` key. Inline entries carry `data` and reusable entries carry a record ID in `ref`. |
| `relation` | `to: string`, `multiple: boolean?` | A record ID, or an ordered array of IDs with `multiple: true`. The target type must be declared in the registry. Writes check that referenced records exist and match `to`. |
| `file` | `multiple: boolean?`, `limit: integer?` | A media record ID, or an ordered array of IDs with `multiple: true`. Writes check that each item exists. `limit` (1 to 100, default 100) requires `multiple`. |
| `image` | `multiple: boolean?`, `limit: integer?` | As `file`, and each referenced media item must have an image original. |
| `table` | `cells: [text, link, image]?`, `header: none\|row\|column\|both?`, `max_rows: integer?`, `max_columns: integer?`, `caption: boolean?` | One rich text `table` node ([ADR 0053](../adr/0053-tables-in-rich-text-and-the-table-field.md)). `cells` defaults to `[text, link]` and must include `text`; `link` allows the link mark and `image` allows library images in cells. `header` defaults to `row`: the first row (`row`), first column (`column`), both, or no cells (`none`) are `tableHeader`. `max_rows` (1 to 100, default 100) and `max_columns` (1 to 20, default 20) bound the grid; `caption` (default `false`) allows `attrs.caption`. The admin edits it with the table editor; a table without text or images is saved as no value. |
| `video` | none | A YouTube, Vimeo or Dailymotion video ([ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md)): `{provider, url, id, hash?, title?, author?, thumbnail?, width?, height?, caption?}`. `url` must name the same video as `provider`, `id` and `hash` (unlisted Vimeo videos); `thumbnail` must be an HTTPS image from the provider; text is plain, `title` and `author` up to 300 characters and `caption` up to 500. Writes may send a bare link, which is stored as provider, ID and canonical link. Provider HTML and other keys are rejected. The admin looks up the title, author and thumbnail through oEmbed when a link is pasted; the default theme renders a thumbnail link that loads the player on click. |

The `menu` type ([ADR 0104](../adr/0104-navigation-menus.md)) takes `records: [type]?` and
`max_depth: integer?` (1 to 5, default 3). It is allowed only at the root of a record type and
cannot be `localized`. Its value is a list of at most 200 items in total. An item has `label`
(a text, or a map from language to text), `record: {type, id}` or `url`, `new_tab`,
`locales: {only | except: [language]}` and `children`. `?expand=` on the field returns the
finished tree of the requested language.

Server-rendered themes can render a validated document with
`{{ record.data.body | rich_text }}`. The filter escapes text and attributes
and reports invalid documents as template errors. APIs return the JSON document.

Absent and `null` values pass for optional fields. The application service
applies defaults to missing publishing scalar, email, URL and multiple-select
values, including those in existing sets, collection entries and block
payloads, before validation. Scalar defaults must conform to the declared
format and limits. Number bounds and
defaults must be finite, and the minimum cannot exceed the maximum.
Collection `limit` must be between 1
and 100. Collection fields cannot contain another collection, and all
structured field nesting is limited to four levels. Field kinds from the
product mandate that are not listed here, such as exact decimal, remain on
the roadmap. The `text` and `textarea` `max_length`
constraints count Unicode scalar values.

### Select fields

Single selection is the default. Use `multiple: true` to store an ordered
array. With multiple selection, `limit` defaults to 100 and accepts 1 through
100. A required field needs at least one choice. An optional field can store
`[]` to clear its selections even when a default is configured. A supplied
default must have the same shape as the field and obey the same limits and
option rules. Option maps must have at least one key, and keys must be non-empty.
Keep option keys stable when editing or translating labels.

```yaml
topics:
  type: select
  multiple: true
  limit: 2
  options:
    news: News
    guide: Guide
  default: [guide, news]
```

Changing cardinality changes the stored JSON shape. Startup validates
current documents and published snapshots against a changed schema and
refuses incompatible values ([ADR 0055](../adr/0055-semantic-schema-change-checks.md)).
Migrate them before starting with the new schema. See [ADR 0036](../adr/0036-validated-text-and-multiple-choices.md)
and the [development guide](../guides/development.md#setup-and-commands).

### Address fields

Email and URL fields store the original spelling, including case and Unicode.
Both reject whitespace, control characters and empty strings. URLs use
`http://` or `https://` followed by a host, with valid percent escapes and
forward slashes. Validation performs syntax checks only. A blank admin input
omits the field, so a declared default can apply. GraphQL writers can send
`null` to clear an optional field while bypassing its default.
See [ADR 0036](../adr/0036-validated-text-and-multiple-choices.md).

```yaml
contact_email:
  type: email
  required: true
  default: "Editor+News@bücher.example"
website:
  type: url
  default: "https://bücher.example/Über"
```

### Slug fields

On a write, a supplied slug is transliterated, lowercased and joined with
hyphens. For example, `Zażółć gęślą jaźń` becomes `zazolc-gesla-jazn`.
A top-level slug can declare `uses` in place of a default. The source must
name a top-level `text` or `textarea` field on the same record type. When a
slug with a source is omitted on creation or explicitly submitted as an
empty string, the service generates it from the current source value. An
update that omits an existing slug retains it even if the source changes.
The admin offers a live suggestion and clearing the input requests
regeneration with or without JavaScript. Uniqueness and slug-based routing
are outside this contract. See [ADR 0032](../adr/0032-publishing-scalar-fields.md).

The admin collection editor renders each entry's declared fields and provides
controls to add, remove and move entries. `set` remains one fixed object;
`collection` repeats entries with a uniform structure. See [ADR
0030](../adr/0030-repeatable-collection-field.md) and the [Seder
glossary](../../GLOSSARY.md) for the terminology and design rationale.
Textarea and select decisions are recorded in [ADR
0031](../adr/0031-textarea-and-select-fields.md).

### Typed blocks

Declare `block` at the record root. Each variant key must be non-empty and
have a `fields` map. The map can contain scalar fields, relations and sets
within the structured depth limit. The limit accepts 1 through 100 and
defaults to 100. A required block field accepts any non-null array within
that limit, including an empty array.

```yaml
body_blocks:
  type: block
  limit: 12
  blocks:
    text:
      fields:
        content: {type: textarea, required: true}
    quote:
      fields:
        content: {type: textarea, required: true}
        attribution: {type: text}
```

Each inline entry has exactly two keys. `type` is the variant key, and `data` holds
the variant's fields. For example, `{"type":"quote","data":{"content":"Keep going.","attribution":"Ada"}}`.
The array order is preserved in storage, GraphQL and templates. Validation
identifies nested errors with paths such as `body_blocks[1].data.content`.
Keep variant keys stable when records already use them. The default theme
renders the example article's `text` and `quote` variants in order.
See [ADR 0033](../adr/0033-typed-block-field.md).

### Reusable components

Declare component record types at the root and allow a component type in a
host block variant using `component`. The two relevant parts of the example
schema are:

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      body_blocks:
        type: block
        blocks:
          cta:
            component: calls_to_action
components:
  calls_to_action:
    name: Calls to action
    singular_name: Call to action
    fields:
      title: {type: text, required: true}
      label: {type: text, required: true}
      destination: {type: url, required: true}
```

In this example, a placement stores
`{"type":"cta","ref":"signup-cta-id"}`. Inline variants still declare
`fields`; a single variant chooses one declaration. The reference ID must
belong to the configured component type. A component can contain inline
blocks. Rendering follows one level of references from the host, up to each
block field's limit.

The admin edits components independently. A public host resolves the
published component or skips that placement while it is unavailable. Draft
preview uses the component's current document and provides unresolved
references to the template. Templates receive component fields in
`block_components[field_name][index]` and preview diagnostics in
`unresolved_components`. The index follows the host list, including any
inline or unresolved entries. The default CTA template uses `web_url` to
accept valid HTTP and HTTPS destinations. Component records use shared values
until the localisation policy is implemented.
See [ADR 0038](../adr/0038-reusable-content-components.md).

### Relation fields

`to` names a collection, singleton or taxonomy declared in the same file,
or the built-in `media` type.
References may target the source type itself. In the authenticated editor,
relation fields search drafts of the target type by their record label
([ADR 0042](../adr/0042-record-labels-and-reference-pickers.md)). Without
JavaScript, editors enter an ID with suggestions for up to 100 records.

With `multiple: true`, the editor provides a row for each referenced record
and saves IDs in the row order. Remove all rows to save an empty array.
Existing duplicates and optional values keep their representation. The same
control is available inside collection entries and block payloads. Sets are
edited as JSON.
See [ADR 0039](../adr/0039-declared-relation-targets.md).

### Filtered record choices

Use a relation's optional `filter` map to limit the choices to records whose
stored draft data matches every scalar condition:

```yaml
reviewer:
  type: relation
  to: authors
  filter:
    active: true
```

The example requires an `active` Boolean field on `authors`. The editor
displays the author's record label and stores the record ID. The same rule
applies to an ordered list when `multiple: true`. Save, publication,
scheduled publication and restoration of a published revision check the
target's eligibility. A target that becomes ineligible remains referenced in
existing published snapshots. See
[ADR 0062](../adr/0062-filtered-record-choices.md).

### Media

Every registry includes the built-in `media` collection
([ADR 0049](../adr/0049-media-uploads-and-original-delivery.md)); a schema
that declares a `media` type fails to load. Reference uploaded files with
`type: file` or `type: image`
([ADR 0050](../adr/0050-file-and-image-fields.md)), or with
`type: relation, to: media`. Media records have editable `title`, `alt`,
`focal_x` and `focal_y` (0 to 1) and upload-only `filename`, `mime`,
`bytes`, `width` and `height`. Writes cannot create media or change the
upload-only fields.

## Validation boundaries

`schema::validate::validate` checks that the selected type exists, the record
value is an object, unknown fields are rejected, and present field values
match the supported scalar or nested shapes. It returns field paths and
messages.

Registry validation resolves relation types at startup and reports their field
paths. It validates field declarations and defaults. The application service
applies defaults on writes and checks relation IDs against storage. GraphQL
`validateDocument` checks the schema and value only. When the file changes,
startup compares it with the stored schema and validates stored content
([ADR 0055](../adr/0055-semantic-schema-change-checks.md)). Source locations
and configuration reload recovery remain planned.

See [the capability assessment](../product/assessment.md) for verified gaps
and the [product charter](../product/charter.md) for the target direction.
