# ADR 0103: Record cards in rich text

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

An article can point to other records only through a separate `relation`
field. A site then knows which records belong to the article, but not where in
the text they go. Editors want to place a record between two paragraphs: an
item copied from an external source ([ADR 0102](0102-external-sources.md)), an
author, or another article.

Rich text accepts a fixed list of nodes. Its `image` node
([ADR 0051](0051-images-in-rich-text.md)) already stores the ID of a media
record and takes part in the shared reference check. `?expand=` returns related
records for `relation`, `image` and `file` fields, but refuses `richtext`.

The [research](../research/external-references.md) compares how other systems
do this and explains why a copy of the record inside the article was rejected.

## Options considered

### Option A: a card that stores the type and ID of a record

- Benefits: one kind of reference for copied and hand-written records; usage
  lookup and deletion protection keep working; a changed name appears
  everywhere without editing articles.
- Costs and risks: every consumer of rich text has a new node to render.

### Option B: a card and an inline link at once

- Benefits: also covers a record mentioned inside a sentence.
- Costs and risks: an inline link needs a page address, and Seder does not know
  the addresses of a site. It also needs rules for link text and for a target
  that is no longer published.

### Option C: a list of content blocks instead of rich text

- Benefits: possible today with a `block` field that holds a relation.
- Costs and risks: editors must split one text into pieces around every card.

## Decision

Option A. An inline link can follow as its own decision.

**Schema.** A `richtext` field lists the types it accepts:

```yaml
body:
  type: richtext
  records: [starships, authors]
```

Each name must be a type that a `relation` can target, except `media`, which
has its own node. Without `records` the field refuses cards, so existing
schemas behave as before.

**Stored node.** A block node, allowed where `embed` is allowed and therefore
not in table cells:

```json
{ "type": "record", "attrs": { "type": "starships", "id": "<record id>" } }
```

Both attributes are required. Other attributes and child content are refused.
A document holds at most 50 cards, the number `?expand=` returns for one field.

**References.** Cards join the shared reference check under the rules of
relation fields. Saving requires an existing record of the stated type,
`references_id` finds the article, and a record in use cannot be deleted.

**API.** The document is returned as stored. `?expand=body` adds the published
records to `_expanded.body` as a list without duplicates, within the existing
limits. A site matches a card to its record by ID. Expansion stops there: cards
inside an expanded record are not followed. GraphQL returns the document as
stored, and generated types include the new node.

**Withdrawn and unpublished records.** The card stays in the document, but the
record is missing from `_expanded`. Sites must skip a card without a record.
Seder's own output does the same. The article can still be published, and the
card returns when the record is published again.

**HTML and Markdown.** The `rich_text` template filter and the `llms` output
write the record's label ([ADR 0042](0042-record-labels-and-reference-pickers.md)).
`seder pull` has no access to labels, so it writes the `title` or `name` of an
expanded record. It warns about each card it leaves out. All of them show only
published records, also in a draft preview.

**Editor.** **Insert record** appears only when the field has `records`. The
editor picks a type, if there are several, and searches with the picker used by
relation fields. The card shows the label, the type and, when the type has an
`image` field, a thumbnail. Withdrawn and unpublished records are marked.
Labels and search results follow the read permissions of the signed-in user.

## Consequences

- Sites that render rich text must handle the `record` node before editors are
  given `records`. Seder cannot check this, so the documentation must say it.
- Seder decides which record appears and where. The site decides how a card
  looks.
- Names of records in cards are not added to the article's search text.
  Including them would mean indexing the article again whenever a record
  changes.
- Removing a type from `records` does not rewrite stored documents. An affected
  document is refused at its next save until the card is removed, and
  `seder verify` reports it.
- A picture that a source provides only as an address gets no thumbnail.
  Loading it would send the editor's browser to another server.
- Editors cannot add text or choose a layout for a single card. That can be
  added as optional attributes later.
