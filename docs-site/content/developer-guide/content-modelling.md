+++
title = "Content modelling"
description = "Define collections, singletons, components, taxonomies, and field options in contenttypes.yaml."
weight = 1
+++

Your content model is code-defined in `contenttypes.yaml` (or split across imported YAML files via `imports:`). Admin forms, server-side validation, REST, GraphQL, MCP schemas, and search indexing all derive from this single definition.

## Minimal example

```yaml
imports:
  - ./schema/taxonomies.yaml

collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
    admin:
      layout: sections
    taxonomies: [topics]
    fields:
      title: {type: text, required: true, max_length: 120, searchable: true}
      slug: {type: slug, uses: title}
      summary: {type: textarea, max_length: 400, searchable: true}
      body: {type: richtext, searchable: true}
      cover_image: {type: image, admin: {placement: sidebar}}
      blocks:
        type: block
        blocks:
          quote:
            fields:
              text: {type: textarea, required: true}
              author: {type: text}
```

## Supported field types

| Category | Field types |
| --- | --- |
| Text & scalars | `text`, `textarea`, `slug`, `email`, `url`, `date`, `datetime`, `number`, `integer`, `boolean` |
| Structured & rich | `richtext` (ProseMirror JSON), `table`, `set`, `collection` (list or `display: table` grid), `block` (typed variants), `json` |
| Choices & relations | `select` (single or `multiple: true`), `relation` (with optional `filter:`) |
| Media & external | `image`, `file`, `video` (oEmbed), `location` (coordinates + geocoding) |

## Presentation options (`admin:`)

- `layout: tabs | sections` on a content type switches between tabbed groups and stacked collapsible sections.
- On individual fields: `label`, `help`, `tab`, `section`, `collapsible`, `collapsed`, `placement: sidebar`, `readonly: true`, `hidden: true`, `display: table` (on `collection`).

## Safe schema evolution

Before starting, Seder compares the semantic schema against stored drafts and published snapshots. Run a dry run at any time:

```sh
seder schema-plan
```

For structural changes (field renames, type conversions, or toggling `localized`), run explicit data migrations:

```sh
seder migrate
```
