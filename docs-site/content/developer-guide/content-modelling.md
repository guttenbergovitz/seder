+++
title = "Content modelling"
description = "The complete reference for contenttypes.yaml: files and imports, record types, taxonomies, components, singletons, forms, webhooks, validation rules and schema evolution."
weight = 2
+++

Seder's content model lives in YAML. One schema describes every record type, field,
form and webhook. Seder validates the schema when it starts, and uses it to build
the editor, the REST and GraphQL types, the MCP tools, the OpenAPI document and
the search index. There is no second copy to keep in step.

This page is the reference. For each field type, see [Field types](@/developer-guide/field-types.md).
For rich text and tables, see [Rich text, tables and embeds](@/developer-guide/rich-text-and-embeds.md).

## Files and imports

Seder reads one root file, `SCHEMA_PATH` (default `./contenttypes.yaml`). A root
file can pull in other files with `imports:`. Paths are relative to the file that
declares them.

Limits: each file is at most 16 MiB, and a file over that size is refused before it is read.
An import chain may nest at most 64 files deep, and one schema may load at most 512 files
in total. Each limit is refused with an error that names the file. A document may expand
to at most 2,000,000 nodes once its YAML aliases are copied in, so a fan-out of one large
anchor is refused.

```yaml
imports:
  - ./schema/taxonomies.yaml
  - ./schema/components.yaml
  - ./schema/articles.yaml
  - ./schema/forms.yaml
```

Each imported file may contain the sections `collections`, `singletons`,
`taxonomies`, `components`, `forms` and `sources`, plus `webhooks` as a list. A key may appear
only once across all files. A duplicate fails startup with a message such as
`Duplicate collections.articles in a.yaml and b.yaml`. Unknown top-level sections
fail startup.

| Top-level section | Contents |
| --- | --- |
| `imports` | Relative paths of other schema files, merged in order. |
| `collections` | Record types with many records. |
| `singletons` | Record types with exactly one record. |
| `taxonomies` | Controlled vocabularies, flat or hierarchical. |
| `components` | Reusable record types placed inside `block` fields. |
| `forms` | Public submission schemas. See [Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md). |
| `webhooks` | Outbound notifications for content events. See [Webhooks](@/developer-guide/webhooks.md). |
| `sources` | Other systems whose items are copied into collections. See [External sources](@/developer-guide/external-sources.md). |

The key `media` is reserved for the built-in media library. Declaring it fails
startup.

## Record types

Collections, singletons, taxonomies and components share one definition shape.
The section they sit in decides how Seder treats them.

| Option | Type | Required | Default | Meaning |
| --- | --- | --- | --- | --- |
| `name` | string | yes | | Plural name, used in navigation and headings. |
| `singular_name` | string | yes | | Singular name, used in buttons and notices. |
| `fields` | map | yes | | Ordered map of field key to [field definition](@/developer-guide/field-types.md). |
| `taxonomies` | list of keys | no | `[]` | Vocabularies to attach. Each adds a relation field under the **Classification** tab. |
| `label` | string | no | `title` or `name` | A field name, or a `{field}` pattern such as `"{last_name}, {first_name}"`. Used for record pickers. |
| `admin` | map | no | `{layout: tabs}` | `layout: tabs` or `layout: sections`. |
| `seo` | `true` or map | no | off | Adds the SEO group. See [SEO](#seo). |
| `localisation` | map | no | `mode: shared` | Localisation policy. See [Localisation architecture](@/developer-guide/localisation-architecture.md). |
| `permissions` | map | no | | Role lists per action. See [Permissions](#permissions). |
| `constants` | map | no | `{}` | Read-only values returned with each record. See [Constants](#constants). |
| `preview_url` | string | no | | Frontend preview URL template. See [Preview URLs](#preview-urls). |
| `versioning` | boolean | no | `false` | Accepted for compatibility. It has no effect: revisions are always recorded. |

Every unknown key fails startup.

### Collections

A collection holds any number of records. Each record has a draft, an optional
published version, a revision history, optional scheduled actions, and a slug.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    label: title
    seo: true
    taxonomies: [topics]
    admin:
      layout: sections
    fields:
      title: {type: text, required: true, max_length: 140, searchable: true}
      slug: {type: slug, uses: title}
      summary: {type: textarea, max_length: 400, searchable: true}
      body: {type: richtext, searchable: true}
      cover: {type: image, admin: {placement: sidebar}}
```

### Singletons

A singleton holds at most one record, such as a site's settings or its homepage.
It appears in the sidebar under **Settings**. It is read at
`/api/v1/singletons/{type}`, not through the list endpoint.

```yaml
singletons:
  site:
    name: Site
    singular_name: Site
    fields:
      site_title: {type: text, required: true, max_length: 80}
      tagline: {type: text, max_length: 160}
      logo: {type: image}
```

### Taxonomies

A taxonomy is a vocabulary of terms. Its records are terms, so they have fields of
their own, usually a title and a slug.

```yaml
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    fields:
      title: {type: text, required: true, max_length: 60}
      slug: {type: slug, uses: title}
```

Attach a taxonomy to a record type with `taxonomies: [topics]`. Seder adds a
multi-value relation field named `topics` under the **Classification** tab, labelled
with the vocabulary's `name`. If you declare a field with the same key yourself,
your declaration is used instead.

**Hierarchical vocabularies.** Set `hierarchical: true` on a taxonomy. Seder adds an
optional single relation named `parent` that points to the same vocabulary. Cycles
are rejected on save, in both SQLite and PostgreSQL. Declare your own `parent` field
only if it is a single, optional relation to the same vocabulary.

```yaml
taxonomies:
  categories:
    name: Categories
    singular_name: Category
    hierarchical: true
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
```

### Components

A component is a reusable record type that appears inside `block` fields. Components
are managed in their own right, so one callout can appear on many pages.

```yaml
components:
  callout:
    name: Callouts
    singular_name: Callout
    label: heading
    fields:
      heading: {type: text, required: true, max_length: 100}
      body: {type: textarea, required: true, max_length: 500}
      link: {type: url}
```

A component cannot contain a block that refers to another component. A component
record that an active record still references cannot be deleted.

## Blocks

A `block` field holds an ordered list of entries. Each entry picks one variant and
fills in its fields. A variant is either inline (`fields:`) or a reference to a
component (`component:`).

```yaml
articles:
  fields:
    sections:
      type: block
      limit: 20
      blocks:
        prose:
          fields:
            body: {type: richtext, required: true}
        callout:
          component: callout
        gallery:
          fields:
            images: {type: image, multiple: true, limit: 12}
```

Rules that the validator enforces:

- A `block` field must be a top-level field of a record type. A block cannot sit
  inside a `set`, `collection` or another block.
- At least one variant is required, and variant keys must be non-empty.
- `limit` is optional and must be between 1 and 100.
- A `component:` reference must name a declared component.

## Permissions

Each record type can list the roles allowed to perform each action. Use it for static
rules that belong with the content type.

```yaml
collections:
  announcements:
    name: Announcements
    singular_name: Announcement
    permissions:
      create: [admin, editor]
      read: [admin, editor, viewer]
      update: [admin, editor]
      publish: [admin]
      delete: [admin]
```

Accepted action keys are `create`, `read`, `update`, `delete` and `publish`. Accepted
role names in YAML are `admin`, `editor` and `viewer`. A role listed here decides
the action. A role not listed here is denied. An action without a list keeps the
default for the role.

Database-managed roles in **Settings → Roles & permissions** take priority over YAML.
They can also restrict record ownership and fields. See
[Accounts, roles and permissions](@/user-guide/accounts-and-roles.md).

`hidden_from_public` lists fields that anonymous readers never receive. The list
applies to every public surface: REST, GraphQL, MCP, llms output and search. Editors
still see and edit those fields, and the published search index omits them.

```yaml
    permissions:
      hidden_from_public: [internal_notes, margin]
```

Names must be fields of the same type; an unknown name fails startup. Changing the
list takes effect at the next start, which rebuilds the search index.

Limits of the list:

- It names top-level fields only. A field inside a block, set or collection cannot be hidden on
  its own, so hide the whole block or keep such values out of the type.
- Public webhook payloads leave out hidden fields. Receivers are treated as public consumers.
- Published-only exports and the git mirror leave out hidden fields, including inside
  translations.
- Signed-in readers with the MCP or REST draft views still see hidden fields, as their role allows.

**`hidden_from_public` vs role field rule `hidden`:** `hidden_from_public` in YAML
applies to anonymous public consumers (public REST/GraphQL, public search, webhooks,
and published-only exports), while signed-in editors still see and edit those fields.
To hide a field from specific signed-in roles across Admin, REST, GraphQL, and MCP,
set that field to **Hidden** under **Settings → Roles & permissions** (see
[Accounts, roles and permissions](@/user-guide/accounts-and-roles.md)).

## Constants

`constants` holds values that belong to the code, not to the editor, for example a
cache hint or a template variant. They are returned with every record but are never
editable. A constant may not share a name with a field.

```yaml
collections:
  landing_pages:
    name: Landing pages
    singular_name: Landing page
    constants:
      cache_seconds: 300
      layout: campaign
```

Constants are limited to a nesting depth of 8 and 65 536 bytes of JSON. The key
`cache_seconds` overrides the public cache lifetime for that type. See
[Configuration](@/getting-started/configuration.md#server-and-database).

## Editor layout

`admin` controls how the editor arranges fields.

| Key | Values | Effect |
| --- | --- | --- |
| `admin.layout` | `tabs` (default), `sections` | Tabs group fields by `tab`. Sections stack them as collapsible blocks. |

Each field can also carry an `admin` map. The map changes presentation only. Stored
data keeps the same shape. The full list of field-level keys is in
[Field types](@/developer-guide/field-types.md#common-options).

Presentation rules the validator enforces:

- `tab` and `section` names must not be empty, have surrounding spaces, or contain
  control characters.
- Only top-level fields can set `placement`, `hidden` or `readonly`.
- A `sidebar` field cannot belong to a tab or a section.
- `collapsible` and `collapsed` require `section`.
- `hidden` and `readonly` cannot both be set.
- `label` is at most 100 characters and `help` at most 500.

## SEO

`seo: true` adds a group named `seo` with seven keys: `title`, `description`,
`canonical`, `noindex`, `nofollow`, `og_title` and `og_description`. Blank values are
filled in when a record is read, so the stored data is not duplicated.

| Key | Derived when blank from |
| --- | --- |
| `title` | The record label. |
| `description` | The `summary` field, otherwise the first `richtext` field. Shortened. |
| `canonical` | The public path of the record. |
| `noindex`, `nofollow` | `false`. |
| `og_title` | The resolved `title`. |
| `og_description` | The resolved `description`. |

To point keys at other fields, pass a map instead of `true`:

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    seo:
      title: headline
      description: summary
      og_title: headline
```

## Preview URLs

`preview_url` tells the editor where to open a draft in your frontend. Placeholders
are `{token}`, `{type}`, `{id}`, `{slug}` and `{locale}`. Without it, the global
`PREVIEW_URL_TEMPLATE` applies. See [REST API: signed previews](@/developer-guide/rest-api.md#signed-previews).

```yaml
collections:
  articles:
    preview_url: "https://site.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}"
```

## Labels

The label is the name editors see when a record is picked, for example in a
relation field. It is resolved in this order:

1. The `label` option of the record type, when it names a field or a `{field}` pattern.
2. The `title` field, then the `name` field.
3. The record ID.

## Forms

A form is a public submission schema. It is not a record type: submissions are not
published, and they are never returned by the content endpoints. See
[Forms, e-mail and form webhooks](@/developer-guide/forms-and-mailer.md) for the full
reference.

## Webhooks

Top-level `webhooks:` declares outbound notifications for `record.published`,
`record.unpublished` and `record.deleted`. See [Webhooks](@/developer-guide/webhooks.md).

## External sources

Top-level `sources:` declares JSON APIs whose items Seder copies into a collection on a
schedule. See [External sources](@/developer-guide/external-sources.md).

## Validation rules

Startup checks the whole schema, and reports every error together. Field options are
checked against their type, so a mistake in one field does not hide the others.

| Area | Rule |
| --- | --- |
| Names | `name` and `singular_name` are required. Unknown keys are errors. |
| Vocabularies | An attached vocabulary must exist. A vocabulary may be attached once per record type. |
| Hierarchy | `parent` must be an optional single relation to the same vocabulary. |
| Components | Keys must be unique and non-empty. A component may not reference another component. |
| Relations | `to` must name a declared type. A `filter` must use a scalar field of that type and a matching value. |
| Slugs | `uses` names a top-level `text` or `textarea` field. `uses` and `default` are exclusive. A `default` must be a canonical slug. |
| Select | At least one option. Option keys are non-empty. `limit` needs `multiple: true` and a value from 1 to 100. |
| Collection | Cannot contain another collection. `limit` is 1 to 100. Nesting depth is at most 4. |
| Block | Only at record root. At least one variant. `limit` is 1 to 100. |
| Assets | `limit` needs `multiple: true`. It is 1 to 100. |
| Numbers | Bounds and defaults must be finite and consistent. |
| JSON | `max_bytes` is 1 to 65 536. `max_depth` is 1 to 8. |
| Menu | Only at record root. `max_depth` is 1 to 5. `records` names declared types, not `media`. |
| Forms | `name` is not empty. `honeypot` must not collide with a field. `webhook_url` and `notify.to` must be valid. |
| Webhooks | Unique names. HTTP or HTTPS URLs. At least one event. `types` is `"*"` or a non-empty list of declared types. |
| Sources | The type is a declared collection with one source. Every mapped field exists, every required field and `id` are mapped, and credentials are `${NAME}` references. |

## Schema evolution

Seder compares the schema you start with against what is stored, so it can tell a
safe change from a dangerous one.

| Change | Result on start |
| --- | --- |
| Add an optional field or type, change a label, help text or layout. | Applied. |
| Remove a field or type that still holds values. | Startup stops. Set `ACCEPT_SCHEMA_CHANGE=1` to keep the values in storage and continue. |
| Change a rule so that stored values no longer pass. | Startup stops. `ACCEPT_SCHEMA_CHANGE` does not override this: change the schema or the content first. |
| Rename a field or change its type. | Treated as a removal plus an addition, or a refusal. Use `seder migrate` to move the data. |

Preview what a change will do before you start the server:

```sh
seder schema-plan
```

If you remove a field on purpose, set `ACCEPT_SCHEMA_CHANGE=1` for the next start.
The stored values stay in the database but are no longer editable. For data
transformations, use an explicit migration:

```sh
seder migrate --dry-run
seder migrate
```

See [Upgrading and migrations](@/getting-started/upgrading.md) for the full procedure.
