# ADR 0073: Integration data fields and configuration constants

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

In Bolt, `hidden` and `data` fields were often overloaded for three distinct
needs:

1. Hiding or locking an editorial field in the admin UI (already covered by
   `admin: { hidden, readonly }` in ADR 0054).
2. Storing structured integration payloads (such as external sync metadata or
   pricing blobs) written by API clients while preventing accidental edits in
   the admin form.
3. Attaching static, configuration-owned constants to a content type (such as
   a layout identifier or fixed channel tag) that belong in `contenttypes.yaml`
   rather than duplicated into every stored record.

Conflating these into presentation-only flags leaks write policy into UI
metadata and pollutes stored documents with static configuration.

## Decision

Seder separates the three concerns explicitly:

### 1. Presentation visibility (unchanged, ADR 0054)

`admin.hidden` and `admin.readonly` remain purely editorial UI controls.

### 2. Integration-managed structured data (`type: json`)

A new `json` field stores arbitrary bounded JSON at its declared field path so
it can also participate in `localisation.mode: fields` when `localized: true`:

```yaml
fields:
  sync_payload:
    type: json
    shape: object       # object (default) | array | any
    write: api          # api (default) | all
    max_bytes: 16384    # default 16384, maximum 65536
    max_depth: 6        # default 6, maximum 8
```

- **Validation:** `validate` checks the top-level JSON shape (`object`,
  `array`, or `any`), maximum nesting depth (`max_depth <= 8`), and serialised
  byte length (`max_bytes <= 65536`).
- **Write policy (independent of presentation):**
  - `write: api` (default): authenticated API writes (`/api/v1` and `/graphql`)
    may set the field; the admin editor renders a read-only JSON preview and
    preserves the stored value on form submit without submitting or overwriting
    it.
  - `write: all`: both API clients and the admin editor (via a validated JSON
    textarea) may update the field.

### 3. Configuration-owned constants (`RecordType.constants`)

Any content type may declare a `constants` map in `contenttypes.yaml`:

```yaml
collections:
  landing_pages:
    name: Landing pages
    singular_name: Landing page
    constants:
      layout: landing
      cache_ttl_seconds: 300
```

- **Ownership:** Constants live exclusively in YAML and are never stored in
  `records.data`. Neither admin forms nor API writes can overwrite them; keys
  must not collide with declared field names.
- **Delivery:**
  - **REST (`/api/v1`):** exposed as `constants` on `RestRecord` (omitted when
    empty).
  - **GraphQL (`/graphql`):** exposed as `Document.constants: JSON`.
  - **Templates (MiniJinja):** exposed as `constants` alongside `record`.

## Consequences

- Write policy is enforced independently of `admin.hidden` / `admin.readonly`.
- Integration payloads are bounded and validated at write time while
  participating cleanly in field-level localisation.
- Static type configuration stays single-source in `contenttypes.yaml` without
  duplicating values across stored documents.
