+++
title = "Content modelling"
description = "How collections, singletons, taxonomies, components, forms, and schema options work in contenttypes.yaml."
weight = 1
+++

Seder reads your entire content model from a root YAML file (`SCHEMA_PATH`, defaulting to `contenttypes.yaml`). Admin forms, server-side validation, REST endpoints, GraphQL types, MCP schemas, and full-text search indexes are all generated from this single source of truth.

## Top-level schema structure

A root `contenttypes.yaml` may contain any combination of eight top-level keys. Unknown keys are rejected on startup (`deny_unknown_fields`).

| Top-level key | Purpose |
| --- | --- |
| `imports` | Optional list of relative YAML file paths merged into the root schema in order. |
| `locales` | Optional instance-level localisation configuration (`default`, `supported`, `fallbacks`). See [Localisation architecture](@/developer-guide/localisation-architecture.md). |
| `collections` | Repeatable content types with many records (articles, pages, products, authors). |
| `singletons` | Content types that hold at most one record (homepage, site settings, navigation). |
| `taxonomies` | Controlled vocabularies — either flat lists (tags) or hierarchical trees (categories). |
| `components` | Reusable structured types referenced inside `block` fields across other content types. |
| `forms` | Public submission schemas validated on the server and triaged in the Admin Forms Inbox. See [Forms and SMTP mailer](@/developer-guide/forms-and-mailer.md). |
| `webhooks` | Outbound HTTP POST notifications fired asynchronously on `record.published`, `record.unpublished`, and `record.deleted` with optional `X-Seder-Signature` HMAC-SHA256 signing and automatic retries. |

### Modular YAML imports

Large schemas can be split into separate files using `imports:` in the root file. Imported files are resolved relative to the file that declares them and merged into the shared registry; duplicate keys across files are rejected on startup.

```yaml
imports:
  - ./schema/locales.yaml
  - ./schema/taxonomies.yaml
  - ./schema/components.yaml
  - ./schema/articles.yaml
  - ./schema/forms.yaml
```

## Record kinds explained

Every record type belongs to one of four kinds. Choose the kind that matches how editors create and reuse its records.

### Collections

A **collection** holds zero or more independent records sharing the same fields — for example `articles`, `pages`, `authors`, or `events`. Each record has its own draft, published snapshot, revision history, schedule, and URL slug.

- The key `media` is reserved for the built-in Media Library collection (`title`, `alt`, `focal_x`, `focal_y`, `filename`, `mime`, `bytes`, `width`, `height`). Declaring your own `media` type fails validation.

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    label: title
    versioning: true
    seo: true
    taxonomies: [topics, tags]
    preview_url: https://site.example.com/api/preview?token={token}&type={type}&id={id}&slug={slug}&locale={locale}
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

A **singleton** holds at most one record for the entire instance — useful for `homepage`, `site_settings`, `header_nav`, or `legal_notice`.

- Uniqueness is enforced atomically in both SQLite and PostgreSQL: attempting to create a second record of a singleton type is rejected.
- In the Admin sidebar, singletons open straight into the editor for that single record rather than a list view.

```yaml
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_title: {type: text, required: true, max_length: 80}
      tagline: {type: text, max_length: 160}
      footer_note: {type: textarea, max_length: 500}
      logo: {type: image}
```

### Taxonomies

A **taxonomy** defines a controlled vocabulary of terms that can be attached to collections, singletons, components, or other taxonomies.

- **Flat taxonomies** (`hierarchical: false`, the default) work like tags or topics.
- **Hierarchical taxonomies** (`hierarchical: true`) work like nested categories or product trees. Seder automatically adds a `parent` single-relation field pointing back to the same taxonomy and rejects cyclic parent chains in both SQLite and PostgreSQL.
- **Attaching a taxonomy:** listing `taxonomies: [topics, tags]` on a content type automatically adds a multi-relation field for each vocabulary (placed under the `Classification` tab in the Admin editor) unless you define that field explicitly yourself.

```yaml
taxonomies:
  categories:
    name: Categories
    singular_name: Category
    hierarchical: true
    label: title
    fields:
      title: {type: text, required: true, max_length: 80}
      slug: {type: slug, uses: title}
      description: {type: textarea, max_length: 300}
  tags:
    name: Tags
    singular_name: Tag
    fields:
      title: {type: text, required: true, max_length: 60}
      slug: {type: slug, uses: title}
```

### Components

A **component** is a reusable content type designed to be referenced from `block` fields in other types — for example a shared `callout`, `promo_banner`, or `newsletter_cta` managed once and placed on multiple pages.

- Inside a `block` field, a variant can either define inline `fields:` or reference a component with `component: <component_key>`.
- Component records are protected from deletion while any active draft or published record still references them.

```yaml
components:
  callout:
    name: Callouts
    singular_name: Callout
    label: heading
    fields:
      heading: {type: text, required: true, max_length: 100}
      body: {type: textarea, required: true, max_length: 500}
      link_url: {type: url}
      link_label: {type: text, max_length: 60}
```

### Forms

A **form** under top-level `forms:` is not a published content type: it defines a public submission schema validated on `POST /api/v1/forms/{key}/submissions`, stored in `form_submissions`, triaged in **Admin → Forms**, and optionally forwarded via SMTP or webhooks. See [Forms and SMTP mailer](@/developer-guide/forms-and-mailer.md) for the complete reference.

### Content webhooks

Declare outbound lifecycle notifications under top-level `webhooks:` to trigger static rebuilds, ISR revalidation, or cache purges whenever content is published, unpublished, or deleted:

```yaml
webhooks:
  - name: deploy_trigger
    url: https://example.com/api/rebuild
    events: [record.published, record.unpublished, record.deleted]
    types: [articles, pages]   # or "*" for all content types
    secret: ${WEBHOOK_DEPLOY_SECRET}
```

Deliveries run asynchronously after the database commit, with a 10-second timeout per attempt. Each delivery makes up to three attempts, waiting 1 s and then 5 s between them. Every request carries `X-Seder-Event`. When `secret` resolves, it also carries `X-Seder-Signature`, an HMAC-SHA256 hex digest of the body. The `${ENV_VAR}` form in `secret` is expanded when a delivery is sent, so the secret never has to live in the YAML.

Moving a record to the Trash fires `record.deleted`, because deleting a record now means trashing it. See [Trash and recovery](@/user-guide/trash.md).

## Content-type options reference

Every entry under `collections`, `singletons`, `taxonomies`, or `components` accepts the following keys:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `name` | string | required | Plural display name shown in navigation and headings. |
| `singular_name` | string | required | Singular display name used in buttons (*New Article*) and notices. |
| `fields` | map | required | Ordered map of field keys to field definitions. See [Field types reference](@/developer-guide/field-types.md). |
| `taxonomies` | list of keys | `[]` | Taxonomy keys attached to this type. Auto-adds multi-relation fields under the `Classification` tab. |
| `versioning` | boolean | `false` | Enables revision history display and restore controls for this type. |
| `hierarchical` | boolean | `false` | Valid on `taxonomies`. Automatically adds a cycle-checked `parent` relation to the same taxonomy. |
| `seo` | boolean or map | unset | Opt-in SEO preset (`true` or custom fallback source mapping). See [SEO preset](#seo-preset) below. |
| `label` | string | auto | Field name (`title`) or `{field}` template (`"{last_name}, {first_name}"`) used to label records in pickers and lists. Defaults to `title` or `name` when present. |
| `localisation` | map | `shared` | Per-type localisation policy (`mode: shared \| fields \| document`, `fallback: none \| default \| chain`). See [Localisation architecture](@/developer-guide/localisation-architecture.md). |
| `permissions` | map | global roles | Optional YAML role lists per action (`create`, `read`, `update`, `delete`, `publish`). Database-managed roles in **Settings → Roles & permissions** override or extend these policies. |
| `constants` | map | `{}` | Read-only configuration values exposed alongside record data in APIs and templates without being editable by users. |
| `admin` | map | `{layout: tabs}` | Editor layout options: `layout: tabs` (tabbed groups) or `layout: sections` (stacked collapsible sections). |
| `preview_url` | string | unset | Consumer frontend draft-preview URL template with `{token}`, `{type}`, `{id}`, `{slug}`, and `{locale}` placeholders. Overrides global `PREVIEW_URL_TEMPLATE`. |

### SEO preset

Setting `seo: true` on a content type adds a structured `seo` group with seven fields: `title`, `description`, `canonical`, `noindex`, `nofollow`, `og_title`, and `og_description`.

- Values left blank by editors are derived at read time from the record's label and first rich-text or text paragraph rather than duplicated in storage.
- You can pass a mapping instead of `true` to point specific SEO keys at particular fields:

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

### Read-only constants

Use `constants:` for code-owned metadata that consuming applications need alongside records (such as a template variant or cache hint) without exposing an editor input:

```yaml
collections:
  landing_pages:
    name: Landing pages
    singular_name: Landing page
    constants:
      cache_seconds: 300
      layout_family: campaign
```

### YAML permissions override

For simple static setups, you can list allowed roles directly on a content type:

```yaml
collections:
  announcements:
    name: Announcements
    singular_name: Announcement
    permissions:
      create: [admin, editor]
      update: [admin, editor]
      publish: [admin]
      delete: [admin]
```

For custom roles, `own`-record ownership scopes, and field-level `editable` / `readonly` / `hidden` rules, manage policies in **Admin → Settings → Roles & permissions**.

## Admin presentation options (`admin:`)

Every field definition accepts an optional `admin:` map controlling how it appears in the Admin editor. None of these options alter the stored JSON shape.

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `label` | string | derived from key | Human-readable label shown above the input. |
| `help` | string | unset | Plain-text editorial guidance rendered below the control. |
| `placement` | `main` \| `sidebar` | `main` | Places the field in the primary editor column or the right-hand publishing sidebar. |
| `tab` | string | `Content` | Groups top-level fields into named tabs (or top-level sections when `admin.layout: sections`). |
| `section` | string | unset | Groups fields visually inside a tab. |
| `collapsible` | boolean | `false` | Renders the named `section` as a collapsible disclosure. |
| `collapsed` | boolean | `false` | Starts a collapsible section closed (implies `collapsible: true`). |
| `display` | `table` | list | Valid on `collection` fields containing single-value sub-fields: edits items as a compact grid instead of stacked cards. |
| `readonly` | boolean | `false` | Shows the stored value without an editable control and preserves it unchanged on save. |
| `hidden` | boolean | `false` | Omits the field from the editor completely while preserving its stored value on save. |

## Safe schema evolution and migrations

On startup, Seder compares the semantic meaning of your YAML schema against stored drafts and published snapshots:

- **Compatible changes** (adding optional fields, changing labels/help text, reformatting YAML) apply immediately.
- **Breaking changes** (removing fields or types that still hold stored data, or tightening validation rules so existing records fail) stop startup with a clear report.

Run a dry-run check at any time without modifying the database:

```sh
seder schema-plan
```

If you intentionally removed a field or type and want to keep existing stored values dormant in the database while starting up, acknowledge the change explicitly with `ACCEPT_SCHEMA_CHANGE=1`.

For structural data transformations — renaming a field, converting a field type, or toggling `localized: true` — use the explicit migration command:

```sh
seder migrate
```
