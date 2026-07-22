# 13. Localisation storage: overlay documents

- Status: accepted
- Date: 2026-07-22
- Amends: ADR 0008 (storage shape), ADR 0009 (revision contents)

## Context

ADR 0008 specified translations as `(record_id, locale, field_path, value)`
rows. Review identified this as EAV for translated fields: filtering and
sorting by a translated field needs per-field pivots; nested structures
(repeater, block) force JSON-in-a-column with path parsing; and revisions
(ADR 0009) become ambiguous — a snapshot of the main document alone omits
translations, a snapshot including them complicates restore.

The rejected alternative — a full document per locale — duplicates shared
fields across locales and requires synchronisation on every shared edit.

## Decision

**Overlay documents.** Translations are stored as one JSON document per
`(record_id, locale)`, containing *only the localised fields* at their
original paths:

```json
{ "title": "...", "body": [ ...blocks... ] }
```

- Reads merge the overlay onto the main document (deep merge at declared
  localised paths) for the requested locale, falling back per the chain.
- Structural fields localise whole: a localised block list lives in the
  overlay as one value.
- FTS indexes are derived; the indexer merges before indexing, one index
  entry per record per locale.
- **Revisions** store a complete, self-contained snapshot: the main
  document plus all locale overlays. Restore writes both back. Drafts,
  restore and history apply uniformly to every locale.

## Consequences

- No per-field pivot: one join per requested locale, JSON operators for
  filtering/sorting on translated fields. Accepted cost of any split
  model; the capability matrix (`03-storage.md`) documents it per engine.
- Shared fields remain single-source in the main document.
- Field-level translation status (translated vs inherited, for the admin)
  derives from overlay key presence — no extra bookkeeping.
- Schema changes to `localized` flags require overlay migration (see
  ADR 0016).
