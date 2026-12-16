+++
title = "Localisation architecture"
description = "Configure instance locales, fallback chains, per-type localisation policies, REST/GraphQL translation endpoints, and hreflang alternates."
weight = 4
+++

Seder supports multi-language content with per-content-type policies so you can mix shared technical records, field-level overlays, and fully independent document editions in one workspace.

## Instance configuration

Declare `locales:` at the top of `contenttypes.yaml` (or an imported file):

```yaml
locales:
  default: en
  supported: [en, pl, de, de-AT]
  fallbacks:
    de-AT: [de]
```

| Key | Type | Description |
| --- | --- | --- |
| `default` | string | Primary locale stored on the base `records` row. Must appear in `supported`. |
| `supported` | list of strings | Every locale accepted by the Admin switcher, REST `?locale=`, GraphQL, and search. |
| `fallbacks` | map (`locale: [targets]`) | Optional ordered fallback chains per locale. Seder automatically appends `default` at the end of a chain when not already listed. |

For the example above, requesting `de-AT` under `chain` fallback resolves in order: `de-AT` → `de` → `en`.

## Per-content-type modes

Configure `localisation:` on any collection, singleton, taxonomy, or reusable component:

| Mode | Storage | Best for |
| --- | --- | --- |
| `shared` *(default)* | Base `records` row only | Global settings, SKUs, non-linguistic reference records. |
| `fields` | Base row + sparse overlays in `record_translations` for fields with `localized: true` | Articles and products where images, dates, prices, or relations are shared while copy is translated. |
| `document` | Base row + complete independent editions in `record_translations` | Landing pages or regional campaigns whose layout, blocks, and media differ per market. |

Each type also chooses its fallback strategy:

| Fallback | Behaviour when a value is missing in the requested locale |
| --- | --- |
| `none` | Returns only explicitly translated values; unpublished or missing locales are not substituted. |
| `default` | Falls back directly to `locales.default`. |
| `chain` | Walks `locales.fallbacks` in order, then `locales.default`. |

### Example: `fields` mode (shared structure, translated copy)

```yaml
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
    fields:
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      body: {type: richtext, localized: true, searchable: true}
      cover_image: {type: image}      # shared across all locales
      published_year: {type: integer} # shared across all locales
```

### Example: `document` mode (independent regional editions)

```yaml
collections:
  landing_pages:
    name: Landing pages
    singular_name: Landing page
    localisation:
      mode: document
      fallback: none
    fields:
      title: {type: text, required: true, searchable: true}
      slug: {type: slug, uses: title}
      hero: {type: image}
      sections:
        type: block
        blocks:
          prose:
            fields:
              body: {type: richtext, required: true}
```

## REST and GraphQL translation workflow

### Read a localised record (REST)

```sh
curl "https://cms.example.com/api/v1/content/articles/by-slug/nowe-wydanie?locale=pl"
```

Published responses include an `alternates` array for building `<link rel="alternate" hreflang="...">` tags:

```json
{
  "id": "0194f1c2-...",
  "type": "articles",
  "locale": "pl",
  "data": {
    "title": "Nowe wydanie",
    "slug": "nowe-wydanie"
  },
  "alternates": [
    {"locale": "en", "slug": "new-release"},
    {"locale": "pl", "slug": "nowe-wydanie"}
  ]
}
```

### Save and publish a translation (REST)

```sh
# 1. Save a Polish translation draft
curl -X PUT https://cms.example.com/api/v1/content/articles/0194f1c2-.../translations/pl \
  -H "Authorization: Bearer $SEDER_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"data": {"title": "Nowe wydanie", "slug": "nowe-wydanie"}}'

# 2. Publish the Polish edition independently of English
curl -X POST https://cms.example.com/api/v1/content/articles/0194f1c2-.../translations/pl/publish \
  -H "Authorization: Bearer $SEDER_TOKEN"
```

Use `POST /api/v1/content/{type}/{id}/translations/{locale}/unpublish` to revert a single locale back to draft without taking other languages offline.

### Locale-aware search and GraphQL

- **REST search:** `GET /api/v1/search?q=wydanie&locale=pl` and `GET /api/v1/search/suggest?q=wyd&locale=pl`.
- **GraphQL:** pass `locale: "pl"` to `getDocument`, `getDocumentBySlug`, `listDocuments`, and `searchDocuments`.

{% notice() %}
Toggling `localized: true` on a field that already holds stored data is a structural change. Run `seder schema-plan` to inspect the impact and `seder migrate` to move existing values cleanly.
{% end %}
