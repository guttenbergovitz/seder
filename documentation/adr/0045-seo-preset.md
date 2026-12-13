# ADR 0045: SEO preset

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Content websites need a page title, description, canonical address,
indexing directives and social sharing data for most public records.
Projects otherwise declare similar fields on every type, each with its own
defaults. Wagtail's Promote tab, Payload's SEO plugin and Yoast in
WordPress derive these values from the content and let editors override
them.

## Options considered

### Built-in preset with fixed semantics

- Benefits: one tested contract; defaults that know about labels, summaries,
  rich text and public addresses; a dedicated admin preview.
- Costs and risks: less flexible than user-defined groups.

### User-defined field presets

- Benefits: projects can reuse any group of fields.
- Costs and risks: no shared meaning for API consumers or the admin preview;
  defaults still need per-project configuration.

## Decision

Record types opt in with `seo: true` or a map that overrides default
sources. The preset adds a reserved `seo` object with `title`,
`description`, `canonical`, `noindex`, `nofollow`, `og_title` and
`og_description`, shown in an SEO tab ([ADR 0044](0044-field-placement-and-derived-defaults.md)).
`og_image` follows the media library ([ADR 0012](0012-media.md)).

Blank values derive at read time:

- `title` from the record label ([ADR 0042](0042-record-labels-and-reference-pickers.md));
- `description` from `summary` or the first rich-text paragraph, shortened
  to 160 characters at a word boundary;
- `canonical` from the record's public address;
- `og_title` and `og_description` from `title` and `description`;
- `noindex` and `nofollow` from `false`.

GraphQL exposes the resolved values and the list of overridden keys. The
admin shows a search result preview and character counts.

## Consequences

- A type cannot declare its own field named `seo` when the preset is on.
- User-defined presets remain possible later without changing this
  contract.
- Sitemaps and robots files are separate decisions.
