# ADR 0037: Localisation policy per content type

- **Status:** Proposed
- **Date:** 2026-12-13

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

Set fallback in the type definition. The proposed choices are `none`,
`default` for the default locale, and `chain` for the configured locale
chain. In field mode the choice applies to a missing localised field value.
In document mode it applies to a missing edition. An explicitly empty value
that passes validation remains a value. The editor identifies inherited
values and writes them only when the editor explicitly supplies a translation.

Configure fallback for a missing public edition separately. Public reads use
published values only. With public fallback disabled, a missing or
unpublished requested edition is unavailable even when the editor can see a
fallback for reference.

## Consequences

- A multilingual page can maintain independent editions. A shared CTA can
  still translate only its label and keep its destination shared.
- Locale selection reports the requested and resolved locale. Public
  fallback, completeness and explicit empty values can be tested independently.
- Document mode extends ADR 0008. The implementation must settle edition
  storage, publication snapshots and migrations without changing the existing
  field overlay contract in ADR 0013.
