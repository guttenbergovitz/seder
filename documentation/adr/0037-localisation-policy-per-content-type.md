# ADR 0037: Localisation policy per content type

- **Status:** Accepted
- **Date:** 2026-12-13
- **Accepted:** 2026-12-14

## Context

[ADR 0008](0008-localisation.md) establishes per-field localisation with a
shared record identity. [ADR 0013](0013-localisation-storage.md) describes the
overlay documents for that mode. Some collections, singletons and reusable
component types need complete language editions. An edition can have its own
title, slug, body and order of sections. Other types share all content or
translate only selected fields.

## Options considered

### Configure translated fields alone

- Benefits: shared values have one source and editors can inherit individual
  missing values.
- Costs: inheriting individual values can produce a mixed-language document
  when the product requires a complete edition.

### Choose the translation policy in each type definition

- Benefits: collection, singleton and component types can select a consistent
  policy for records, editor forms, fallback and publication.
- Costs: the registry and publication flow must enforce the selected mode and
  handle migrations when the policy changes.

## Decision

Declare localisation when defining a collection, singleton or reusable
component type. A type selects one of three modes:

| Mode | Editorial values |
| --- | --- |
| Shared | One content value per field for all locales. This is the default for types that omit a policy. |
| Fields | Values marked `localized` support per-field translations under ADRs 0008 and 0013. All other values remain shared. |
| Document | Each locale can have a complete edition of the editable document under the same logical record ID. Each edition has its own validation and publication state. |

System identity remains stable in all modes. Structured fields, including
block lists, are whole values in field mode. In document mode, an edition
contains its own block list and can add, remove or reorder entries. Resolution
selects one complete document in that mode. Inline blocks follow their
owning field's policy. A referenced component uses the policy of its own type.

Set fallback in the type definition under `localisation`:

```yaml
locales:
  default: en
  supported: [en, pl, de, pt, pt-BR]
  fallbacks:
    pt-BR: [pt, en]
    pl: [en]

collections:
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: document        # shared (default) | fields | document
      fallback: chain       # none | default | chain (editorial fallback; default: chain)
      public_fallback: none # none | default | chain (public delivery fallback; default: none)
```

In `fields` mode, top-level fields that translate declare `localized: true`
(relations, `file`, `image`, and nested sub-fields cannot declare `localized: true`;
structural fields `set`, `collection`, and `block` localise as whole values).
An explicitly empty value (`""`, `[]`) that passes validation remains a value
and overrides fallback; a missing key or `null` inherits from the fallback
chain. The editor identifies inherited values and writes them only when the
editor explicitly supplies a translation.

Configure fallback for a missing public edition separately via
`public_fallback`. Public reads use published values only. With public fallback
set to `none`, a missing or unpublished requested edition is unavailable even
when the editor can see a fallback for reference.

### Storage and publication snapshots

Non-default locale data is stored in `record_translations` keyed by
`(record_id, locale)` with its own `data`, `revision`, `published_revision`,
`published_data`, and `updated_at`:

- In `shared` mode, no translation rows are stored.
- In `fields` mode, `records.data` holds shared fields and default-locale
  values; `record_translations.data` stores the overlay JSON of localised
  fields only (ADR 0013), and `published_data` stores the published overlay
  snapshot for that locale.
- In `document` mode, `records.data` holds the default-locale edition;
  `record_translations.data` stores a complete edition document for that
  locale with independent validation and publication state.
- Deleting a record deletes its translation rows and checks inbound references
  across both base records and translation rows.

## Consequences

- A multilingual page can maintain independent editions. A shared CTA can
  still translate only its label and keep its destination shared.
- Locale selection reports the requested locale, resolved locale, and
  available published alternates (for canonical URLs and `hreflang` links).
  Public fallback, completeness and explicit empty values are tested
  independently.
- Document mode extends ADR 0008 and shares `record_translations` with the
  field overlay contract in ADR 0013.
