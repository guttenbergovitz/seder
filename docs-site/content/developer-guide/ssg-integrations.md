+++
title = "Static site generators (Astro, Zola, Hugo)"
description = "Incremental builds for Astro 5+, Zola, and Hugo using GET /api/v1/manifest, ETag 304 short-circuiting, content_hash diffs, and reference-graph invalidation."
weight = 12
+++

Seder treats static site generators as first-class consumers (ADR 0095, ADR 0097).
Every integration below builds on the same incremental HTTP protocol:

1. Request `GET /api/v1/manifest` with the saved `If-None-Match` (`ETag`).
2. Stop immediately on `304 Not Modified` with zero record requests.
3. On `200 OK`, compare each item's `content_hash` against the previous build state,
   cascade invalidation across outbound `references` (so updating a shared banner or
   taxonomy re-fetches every page that links to it), fetch only changed records, and
   remove unpublished items cleanly.

## Astro 5+ (Content Layer API)

Seder ships a zero-dependency, strict TypeScript (zero `any`) Astro 5+ Content Layer
loader in `integrations/astro/` (`@seder-cms/astro-loader`).

### Configure a collection

```ts
// src/content.config.ts
import { defineCollection } from 'astro:content';
import { sederLoader } from '@seder-cms/astro-loader';

export const collections = {
  articles: defineCollection({
    loader: sederLoader({
      url: import.meta.env.SEDER_URL,
      type: 'articles',
      expand: 'author,banner',
    }),
  }),
};
```

Pair the loader with strict generated types from the CLI:

```sh
seder codegen ts --out src/seder-types.ts --force
```

### Options

| Option | Default | Purpose |
| --- | --- | --- |
| `url` | **required** | Base URL of the Seder server (`https://`, or `http://` for loopback hosts only). |
| `type` | **required** | Content type key declared in `contenttypes.yaml`. |
| `locale` | unset | Optional locale code passed to `/api/v1/manifest` and record fetches. |
| `expand` | unset | Comma-separated relation fields to embed via `?expand=`. |
| `token` | unset | Optional personal API bearer token. |
| `includeReferenceChanges` | `true` | Re-fetch items whose referenced targets changed or were unpublished. |

Astro persists the loader's `meta` and `store` across builds, so unchanged builds
short-circuit on `304 Not Modified` without touching `/api/v1/content/...`.

## Zola (`seder pull --target zola`)

Zola builds from Markdown files with TOML (`+++`) frontmatter. The `seder pull`
subcommand runs strictly over HTTP (no database access required) and writes
ready-to-build Zola content directories:

```sh
seder pull \
  --url https://cms.example.org \
  --target zola \
  --type articles \
  --expand banner \
  --out ./content \
  --state ./.seder-sync.json
```

What `seder pull --target zola` does:

- Writes `<out>/<type>/<slug>.md` (or `<slug>.<locale>.md` for localised records)
  atomically with `+++` TOML frontmatter (`title`, `slug`, `date`, `updated`, and
  `[extra]` carrying `seder_id`, `seder_type`, `seder_revision`, `seder_content_hash`,
  and all scalar/expanded fields) plus rendered Markdown from `richtext` fields.
- Links rich text images to Seder with absolute addresses, such as
  `https://cms.example.org/media/<id>/original.png`. An image that is not published is
  left out with a warning.
- Writes the `title` or `name` of each record card in bold. Name the rich text field in
  `--expand` for this, such as `--expand body`; a card that is not expanded is left out
  with a warning.
- Creates a minimal `<out>/<type>/_index.md` if one does not already exist, never
  overwriting an operator-authored `_index.md`.
- Tracks synced files in `--state` (`.seder-sync.json`) and deletes only previously
  tracked files that disappear from the manifest — manual files such as `README.md`
  are never touched.

## Hugo (`seder pull --target hugo`)

Hugo uses YAML (`---`) frontmatter with custom fields under `params:`:

```sh
seder pull \
  --url https://cms.example.org \
  --target hugo \
  --out ./content \
  --state ./.seder-sync.json
```

Use `--dry-run --json` in pull requests or pre-build gates to inspect how many
records will be fetched, kept unchanged, or removed without writing to disk.

## Dates and events in front matter

In both targets, the front matter `date` is when the record was created, not a date of your
content. Your own `date` and `datetime` fields arrive as text under `extra` (Zola) or `params`
(Hugo): `"2027-05-14"`, `"2027-05"` or `"2027"` according to the field's precision, and
date-times in UTC, whatever `timezone` the editor uses. Convert to local time in the template.

`seder pull` does not filter by date. Select upcoming events in the template, or query the API
with [range predicates](@/developer-guide/rest-api.md#predicates).

## Incremental CI/CD workflow (GitHub Actions)

Cache `--state` and `./content` between CI runs so every webhook-triggered rebuild
fetches only the records that changed:

```yaml
- name: Restore synced content cache
  uses: actions/cache@v4
  with:
    path: |
      content
      .seder-sync.json
    key: seder-content-${{ github.ref_name }}

- name: Pull incremental updates from Seder
  run: |
    seder pull \
      --url "${{ vars.SEDER_URL }}" \
      --target zola \
      --out ./content \
      --state ./.seder-sync.json

- name: Build static site
  run: zola build
```

Trigger this workflow automatically from Seder by adding a content webhook for
`record.published` and `record.unpublished` in `contenttypes.yaml` (see
[Webhooks](@/developer-guide/webhooks.md)).
