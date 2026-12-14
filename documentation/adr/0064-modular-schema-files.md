# ADR 0064: Modular content schema files

- **Status:** Accepted
- **Date:** 2026-12-14

## Context

This decision supersedes the single-file editing boundary in
[ADR 0063](0063-development-schema-editor.md).

A growing content model benefits from small files. The configured schema path
is also used by start-up checks and the development editor, which must agree
on the complete model and protect existing content.

## Options considered

Implicitly loading a directory is convenient but hides ordering and makes an
unrelated file affect the active schema. Explicit imports provide a reviewable
entry point and preserve the existing single-file configuration.

## Decision

A schema file may declare an ordered `imports` list of relative YAML paths.
Each imported file uses the same content schema grammar and may itself import
files. Imports resolve relative to the file declaring them. The composed
registry retains declaration order and duplicate type definitions are errors.
Cycles and inaccessible files are reported with their paths. Start-up,
`schema-plan` and the development editor validate the same composed registry.

The development editor only writes files reachable from the configured entry
file, validates changes against the complete composition and checks the
composition for concurrent disk edits. Each save replaces one file atomically.

## Consequences

Existing single-file schemas remain valid. Operators must provide read access
to imported files and write access to the selected file and its directory for
editing. The composition is read from local files, and links between files are
part of the deployment configuration.
