# ADR 0071: Transition and deprecation policy for built-in public HTML routes

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

ADR 0057 established that Seder delivers content through GraphQL (`/graphql`)
and REST (`/api/v1`) while consuming applications own public presentation,
routing and site themes. Seder still ships two legacy public-rendering paths
from Slice 1:

- `GET /{record_type}/{id}` — renders a published record through the MiniJinja
  template configured by `TEMPLATE_PATH`.
- `GET /admin/records/{id}/preview` — renders a draft record through the same
  template, linked from the admin draft-preview dialog.

Existing deployments and browser tests still exercise these routes, so removing
them abruptly would break upgrades without giving operators a transition path.

## Options considered

### Option A: Remove built-in public HTML routes immediately

- Benefits: Removes `minijinja` and legacy template code at once.
- Costs and risks: Breaks existing deployments relying on `/{record_type}/{id}`
  before operators migrate to `/api/v1` or `/graphql`, and leaves no themed
  draft preview until consumer preview integration exists.

### Option B: Two-phase deprecation with `ENABLE_PUBLIC_HTML` opt-out

- Benefits: Preserves backwards compatibility for existing installations; lets
  headless deployments disable legacy public HTML immediately via
  `ENABLE_PUBLIC_HTML=0`; signals deprecation in HTTP headers (`Deprecation:
  true`, `Link: </api/v1>; rel="successor-version"`); keeps `/admin`,
  `/graphql`, `/api/v1` and `/media` unaffected.
- Costs and risks: Keeps `minijinja` and the legacy template route until 1.0.

## Decision

Adopt Option B:

1. **Preserved permanently:** `/admin/*`, `/graphql`, `/api/v1/*`, `/media/*`,
   `/health` and `/favicon.ico` are part of the headless product contract and
   remain unaffected throughout the transition.
2. **Phase 1 (0.19.x — Deprecation and opt-out):**
   - Add `ENABLE_PUBLIC_HTML` (defaults to `1` for backwards compatibility).
   - When enabled, `GET /{record_type}/{id}` continues rendering through
     `TEMPLATE_PATH` and sends `Deprecation: true` and
     `Link: </api/v1>; rel="successor-version"` response headers.
   - When `ENABLE_PUBLIC_HTML=0`, `GET /{record_type}/{id}` returns
     `404 Not Found` while `/admin`, `/graphql`, `/api/v1` and `/media` stay
     fully operational.
   - `GET /admin/records/{id}/preview` remains available for authenticated
     editors alongside the JSON API preview dialog until a consumer-rendered
     preview integration replaces it.
3. **Phase 2 (1.0.0 — Removal):**
   - Remove `GET /{record_type}/{id}`, `GET /admin/records/{id}/preview`,
     `TEMPLATE_PATH`, `ENABLE_PUBLIC_HTML`, `themes/default/templates/` and
     the `minijinja` dependency.

## Consequences

- New headless deployments can disable legacy public HTML immediately by
  setting `ENABLE_PUBLIC_HTML=0`.
- Existing installations can migrate consumers to `/api/v1` or `/graphql`
  without downtime and verify readiness by toggling `ENABLE_PUBLIC_HTML=0`
  before upgrading to 1.0.
