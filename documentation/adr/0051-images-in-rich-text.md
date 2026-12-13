# ADR 0051: Images in rich text

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

[ADR 0041](0041-text-only-rich-text.md) limits rich text to text nodes and
treats a document as one value for localisation. Editors need images from
the media library ([ADR 0049](0049-media-uploads-and-original-delivery.md))
inside body text. Delivery URLs change with publication state and, later,
with Murklet derivatives ([ADR 0048](0048-image-delivery-through-embedded-murklet.md)),
so a document must not store them.

## Options considered

### Store the media ID with per-use alternative text and caption

- Benefits: one asset can appear in many places with text that fits each
  context; the text is translated with the document.
- Costs and risks: the same alternative text may be repeated by hand.

### Use only the media item's alternative text

- Benefits: one place to edit.
- Costs and risks: alternative text depends on context, and a shared value
  cannot be translated per document.

## Decision

Add a block `image` node, allowed wherever block nodes are:
`{"type": "image", "attrs": {"media": "<id>", "alt": "…", "caption": "…"}}`.
`media` is required and holds a media record ID, never a URL. `alt` (at most
1,000 characters) and `caption` (at most 500) are optional plain text and
count towards the document text limit. Unknown attributes and child content
are rejected.

Image references take part in the shared reference rules: writes require an
existing media item with an image original, and the item cannot be deleted
while a document uses it. The renderer escapes all values, uses the node's
`alt` or else the media item's, and omits images whose media is not
available in the requested mode, so public pages never show unpublished
media. Without a resolver, image nodes are omitted.

Localisation policy: the media ID is shared across locales; `alt` and
`caption` are part of the document and are translated with it under ADR
0041's whole-document rule. A locale edition can point at a different media
item.

## Consequences

- The editor inserts images through a library search and edits a selected
  image's text; pasted foreign images are dropped.
- Responsive sizes arrive with Murklet presets without changing stored
  documents.
