# ADR 0041: Text-only rich text

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0022](0022-richtext.md) chooses Tiptap and ProseMirror JSON for rich text.
Seder needs a first editorial subset that fits its server-rendered admin, Rust
builds and shared validation on all writes.

## Options considered

### Package a local editor for an explicit subset

- Benefits: releases carry a self-hosted editor asset and a stable document
  contract. The service can validate and render the same subset on both APIs.
- Costs: the editor asset and its locked packages need a reproducible build.

### Enable the editor's full schema from its default package

- Benefits: more formatting is immediately available.
- Costs: saved documents can depend on extensions and attributes that the
  service, themes and localisation work cannot yet interpret.

## Decision

Add a `richtext` field that stores a ProseMirror document with paragraphs,
headings at levels 2 to 4, lists, quotations, line breaks and text with
bold, italic or link marks. Links accept absolute HTTP or HTTPS addresses,
root-relative paths and fragment references. Persist the original JSON and
reject unsupported nodes, marks, attributes and link destinations at their
field paths. The Rust renderer generates HTML from the same validated tree.

Compile the pinned Tiptap editor into a checked-in asset served by the admin.
Use the shared styles and toolbar controls in the admin and the development
catalogue. The asset can be rebuilt with npm. Ordinary Rust and container
builds use the committed asset.

## Consequences

- Sets can contain the field in JSON. Collections and typed block payloads
  can use the interactive editor alongside other fields.
- A rich-text document is one value for future localisation and fallback.
- Media nodes, embed nodes and custom rich-text extensions follow their own
  contracts. Existing CTA block references retain their own lifecycle.
