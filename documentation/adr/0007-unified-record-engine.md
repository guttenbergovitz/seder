# 7. Unified record engine with three kinds

- Status: Accepted in part. Taxonomy assignment storage is superseded by [ADR 0061](0061-taxonomy-assignments-as-relations.md).
- Date: 2026-07-22

## Context

The initial grammar special-cased taxonomies (name + slug + hierarchy flag)
alongside content types, and had no answer for single-record content
(homepage settings, global configuration). The research (`research/`
directory, especially `synthesis.md`) established:

- Taxonomy is not special: Drupal models vocabularies as bundles of an
  ordinary fieldable entity; Directus models categories as a collection with
  a self-relation. Bolt's special-cased `behaves_like` taxonomy is the
  outlier.
- Single-record types exist in Payload (*globals*) and Directus
  (*singletons*); their absence in Bolt is a felt gap.

## Decision

One record engine with three kinds, exposed directly in the YAML grammar:

```yaml
collections:  { ... }   # multi-record types (articles, team_members)
singletons:   { ... }   # single-record types (site_settings, homepage)
taxonomies:   { ... }   # term types (tags, sections), records with hierarchy
```

All three share: field definitions, validation, revisions, localisation,
relations, and storage. Differences are limited to behaviour: singletons have
exactly one record and single-object API endpoints; taxonomies have built-in
`name`/`slug` fields and optional self-hierarchy (`hierarchical: true`).

## Consequences

- One validation path, one storage path, one API derivation for all record
  kinds.
- The YAML grammar uses `collections` / `singletons` / `taxonomies` as
  top-level sections — nomenclature follows Directus/Payload, not Bolt's
  `content_types`.
- Rejected: Bolt-style separate engines per kind (divergent behaviour, the
  `behaves_like` special cases); Drupal-style config entities (machinery we
  do not need under a YAML registry); Wagtail-style page tree (routing is
  the consumer's concern).
- Taxonomy assignments remain relational joins, not document fields.
