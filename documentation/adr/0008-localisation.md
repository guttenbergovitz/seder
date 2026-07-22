# 8. Localisation model

- Status: accepted
- Date: 2026-07-22
- Amended by: ADR 0013 (storage shape: overlay documents instead of
  per-field rows)

## Context

Localisation is an explicit requirement. The research shows two models:

- **Per-field translation** — one record identity across languages; fields
  marked translatable carry per-locale values; the rest is shared. Used by
  Drupal (content translation), Bolt (`localize: true` + translation table),
  Payload (`localized: true`).
- **Per-record copies** — each translation is a separate record linked to
  its source. Used by Wagtail (`translation_key` + `locale`) and Grav
  (per-language files). Shares nothing structural; every shared-field change
  must be repeated.

## Decision

Per-field localisation:

- Fields declare `localized: true` (default `false`).
- Translated values are stored **outside the main document**, in a
  translations table: `(record_id, locale, field_path, value)`. The main
  JSON document always holds the default-locale value.
- Supported locales and **fallback chains** are instance configuration:
  `pt-BR → pt → en` (chain semantics from Payload).
- The API selects locale via parameter, with explicit fallback control.
- **Editing semantics**: when editing a non-default locale, an untranslated
  field displays its resolved fallback value — first hit in the fallback
  chain, ultimately the default locale — as the editing baseline. A field
  becomes a translation only when explicitly modified and saved in that
  locale; until then it stays inherited and tracks fallback changes.
- Relations, media references and system fields are not localised initially
  — they are shared across locales.

## Consequences

- One record identity per piece of content; URLs/slugs may still be
  localised because `slug` is an ordinary localisable field.
- Reads resolve: requested locale → fallback chain → default locale. The
  resolution rule is uniform and testable.
- Structural fields (set, repeater, block) are localisable as a whole; a
  localised block field has per-locale block lists, not per-locale
  sub-fields.
- Rejected: per-record copies (Wagtail/Grav) — duplicate identity and
  repeated shared edits; full-document translation storage — loses the
  shared-fields property.
- The admin needs a per-locale editing view; noted as admin scope.
