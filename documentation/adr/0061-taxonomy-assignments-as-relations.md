# ADR 0061: Taxonomy assignments use content relations

- **Status:** Accepted
- **Date:** 2026-12-14
- **Supersedes in part:** The separate join requirement for taxonomy
  assignments in [ADR 0007](0007-unified-record-engine.md).

## Context

Taxonomy terms are fieldable records. The same relation pickers,
validation, publication snapshots and inverse queries already work with
terms. A content type also needs a concise way to declare the vocabularies
its editors can use.

## Options considered

### Keep a separate taxonomy assignment store

Separate joins could support an optimised taxonomy index immediately.
This would introduce a second update path and require separate lifecycle
rules for drafts, publication and deletion.

### Generate assignment fields from vocabulary declarations

Reuse references to term records. Assignment edits go through the same
field validation and revision rules as other content. The query service
can index these fields later alongside other references.

## Decision

Each vocabulary named in a type's `taxonomies` list supplies a relation
field whose key is the vocabulary key. The default field is optional and
holds an ordered list of term IDs. A matching explicit relation to that
vocabulary can set the cardinality, requirements and editor metadata.
Unknown vocabularies, ambiguous keys and incompatible fields are schema
errors.

The editor groups generated fields under Classification. These pickers
assign existing terms. Editors create terms in Vocabularies. Published
content exposes the assignment through its normal `data` fields and
inverse reference queries.

## Consequences

- Draft, published and scheduled revisions use the existing record format.
- The API preserves term IDs, the target vocabulary and selection order.
- Declared fields become part of the effective schema. Removing a
  declaration removes only its generated field. Existing explicit fields
  keep their own declarations and schema change rules.
