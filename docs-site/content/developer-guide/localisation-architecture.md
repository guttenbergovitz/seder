+++
title = "Localisation architecture"
description = "Configure instance locales, fallback chains, per-type localisation policies, and hreflang alternates."
weight = 2
+++

Seder supports multi-language content with per-content-type policies so you can mix shared technical records, field-level overlays, and fully independent document editions in one workspace.

## Instance configuration

Declare `locales:` at the top of `contenttypes.yaml`:

```yaml
locales:
  default: en
  supported: [en, pl, de, de-AT]
  fallbacks:
    de-AT: [de]
```

## Per-content-type modes

Configure `localisation:` on any collection, singleton, or reusable component:

| Mode | Storage | Best for |
| --- | --- | --- |
| `shared` *(default)* | Base `records` row only | Global settings, SKUs, non-linguistic data. |
| `fields` | Base row + sparse overlays in `record_translations` for fields with `localized: true` | Articles and products where images, dates, or relations are shared while copy is translated. |
| `document` | Base row + complete independent editions in `record_translations` | Landing pages whose layout, blocks, and media differ per market. |

Each type also chooses its fallback strategy (`none`, `default`, or `chain`) independently for editorial preview and public delivery.

## Consuming localised content

- **REST:** pass `?locale=pl` to `/api/v1/content/{type}`, `/api/v1/content/{type}/{id}`, `/api/v1/content/{type}/by-slug/{slug}`, `/api/v1/search`, and `/api/v1/search/suggest`.
- **GraphQL:** pass `locale: "pl"` to `getDocument`, `getDocumentBySlug`, `listDocuments`, and `searchDocuments`.
- **SEO `hreflang`:** responses include an `alternates` array listing every published locale variant and its localised slug.
