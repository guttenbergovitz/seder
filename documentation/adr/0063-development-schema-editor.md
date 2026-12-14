# ADR 0063: Opt-in development schema editing

- **Status:** Superseded in part by ADR 0064
- **Date:** 2026-12-14

## Context

Developers want to edit and apply content type definitions from the admin.
A schema update affects the editor, GraphQL and scheduled publication.
Those consumers must agree on the active registry. Invalid YAML or a
schema incompatible with stored content must leave the app usable.

## Options considered

### Save YAML for the next process start

The existing start-up check remains the only activation path. Developers
need access to the process supervisor each time they edit the schema.

### Validate and activate a development schema in-process

The admin can show the change report and activate a compatible revision
without restarting. The process must coordinate request handling with
validation and activation.

## Decision

Settings is available to the authenticated admin. Enable schema editing
explicitly for a single development process. Limit writes to the configured
schema file and apply the existing schema-change rules without destructive
acknowledgement. Protect form actions with the existing CSRF token. Detect
stale edits using the version of the file shown in the editor.

Ordinary content requests and the scheduler hold a read permit for their
active state. A reload obtains the write permit, validates the candidate
and replaces the registry, application service and GraphQL schema together.
An accepted file edit uses a staged file in the same directory and an atomic
rename.

## Consequences

- Existing admin sessions remain valid after reload.
- Other processes using the database are outside the development reload
  boundary. Coordinate deployment schema changes through the start-up check.
- External edits can be checked by reloading them from disk. Rejected edits
  on disk stay available for correction and the active schema stays in use.
