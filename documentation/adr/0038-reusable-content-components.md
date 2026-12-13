# ADR 0038: Reusable content components

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

A page can own a local quotation or use a CTA shared by many pages. A shared
CTA needs an identity, an editorial lifecycle and its own translation
policy. The [Directus Builder](https://directus.com/docs/guides/data-model/interfaces#builder-m2a)
models the equivalent composition as references to records from allowed
collections.

## Options considered

### Copy a component into each page

- Benefits: every page can edit and publish the copy independently.
- Costs: changing a shared CTA requires finding and updating its copies.

### Reference independently edited components

- Benefits: many pages can reuse one component. The component has a separate
  translation and publication lifecycle.
- Costs: the editor needs a picker, and public rendering must resolve
  references against the appropriate published component editions.

## Decision

Define reusable types under `components` with the same field model as
collections and unique keys across the registry. A component instance is
an independently edited content record with a stable ID. The initial
implementation uses shared values. A component type will declare its own
localisation and fallback policy under [proposed ADR
0037](0037-localisation-policy-per-content-type.md).

Extend the ordered block list in [ADR 0033](0033-typed-block-field.md) with
reference variants. A host field declares a variant with `component:
<type-key>` in place of its `fields` map. An inline entry stores its data on
the host. A reference entry stores
the target ID and leaves the component data in its own record. A page may
interleave both entry shapes.

```json
[
  {"type": "text", "data": {"content": "Join the workshop."}},
  {"type": "cta", "ref": "signup-cta-id"}
]
```

The host owns the order and which components appear in its list. The
component owns its label, destination, translated fields or editions, and
publication state. Preview and public reads select the host edition first,
then resolve each target starting from that edition's resolved locale. A
component applies its own fallback policy. Public hosts only resolve
published component values. In shared mode, draft preview reads the
component's current draft and public composition reads its published
snapshot by ID. Component records have no standalone public HTML page.

## Consequences

- Publishing an updated CTA updates each host that references it. A draft
  update has no effect on a published host.
- Hosts can keep different positions and sequences for the same components.
- When a component cannot be resolved in the host locale and fallback is
  disabled, the public composition omits that component. Admin preview
  identifies the unresolved reference and its requested locale.
- Writes check reference existence and the allowed type. Both active
  document versions restrict deletion under [ADR 0040](0040-restrict-deletion-of-referenced-records.md).
- Composition follows one hop and uses the block field's item limit.
  Component types can declare inline blocks. Reference variants belong
  to host types, so rendering cannot traverse cycles.
