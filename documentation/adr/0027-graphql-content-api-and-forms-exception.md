# 27. GraphQL content API with a forms exception

- Status: Superseded by [ADR 0057](0057-headless-content-delivery.md)
- Date: 2026-12-12
- Supersedes if accepted: ADR 0005's absolute GraphQL-only external API claim

## Context

ADR 0005 makes GraphQL the sole API interface for v1 and says the admin uses
it for all data fetching. ADR 0010 separately defines REST endpoints for
public form definitions and submissions. Both are accepted, but their scope
is inconsistent. The product direction adds an in-process admin and public
renderer using shared application services (proposed by ADR 0024), not
internal HTTP calls.

## Decision

Proposed: retain GraphQL as the public content API. Keep the narrowly scoped
REST form definition and submission endpoints in ADR 0010 as an explicit
exception, if and when forms are implemented. The admin and templates call
application services directly; they are not required to call GraphQL over
HTTP. No general REST API is introduced by this exception.

## Alternatives considered

- **Remove the REST form contract and expose forms only through GraphQL.**
  Preserves a single external transport, but changes the accepted ADR 0010
  contract and may make public form consumers less direct.
- **Keep both ADRs unchanged.** Preserves history but leaves an ambiguous
  promise about whether all external APIs must be GraphQL.
- **Define a narrow REST exception for forms.** Makes the boundary explicit
  while limiting the additional transport and test surface.

## Consequences

- ADR 0005 remains the content API decision; its absolute wording is
  superseded if this proposal is accepted.
- ADR 0010 remains the source of the forms contract, which is not yet
  implemented.
- New public REST endpoints require a separate decision and concrete need.
- Admin and renderer integrations depend on ADR 0024's shared service layer.
- GraphQL and REST form handlers must call the same validation, permission
  and submission services.

## Acceptance criteria

Before acceptance, document the public API boundary and demonstrate that a
form submission over REST and a corresponding internal/admin use case share
validation and authorisation behaviour. Do not mark the forms endpoints as
implemented until their integration tests pass.
