# `@seder-cms/astro-loader`

Zero-dependency, strict TypeScript Astro 5+ Content Layer loader for [Seder CMS](https://github.com/guttenbergovitz/seder) (ADR 0097).

## Usage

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

Pair with `seder codegen ts --out src/seder-types.ts` for strict end-to-end typing with zero `any`.

## How incremental builds work

1. Sends `GET /api/v1/manifest` with `If-None-Match` from Astro's persisted `meta`.
2. Returns immediately on `304 Not Modified` with zero record requests.
3. On `200 OK`, diffs per-record `content_hash` values, cascades invalidation across outbound `references`, fetches only new or invalidated records, and deletes unpublished entries from Astro's `store`.
