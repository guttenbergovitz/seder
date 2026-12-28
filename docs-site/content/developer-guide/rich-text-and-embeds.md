+++
title = "Rich text, tables and embeds"
description = "The exact document model for richtext fields: allowed nodes, marks and attributes, limits, tables, images, record cards and embeds, and how each appears in the editor and in API responses."
weight = 4
+++

A `richtext` field stores a validated document tree, not HTML. Seder checks every node
against an allowlist when a record is saved, so the API only ever returns well-formed
content. Your frontend decides how to render it. The same node model is used by the
standalone `table` field.

## Document shape

A value is a JSON object with `"type": "doc"` and a `content` array of block nodes.

```json
{
  "type": "doc",
  "content": [
    {
      "type": "heading",
      "attrs": { "level": 2 },
      "content": [{ "type": "text", "text": "Harbour notes" }]
    },
    {
      "type": "paragraph",
      "content": [
        { "type": "text", "text": "Read the " },
        {
          "type": "text",
          "text": "guide",
          "marks": [{ "type": "link", "attrs": { "href": "https://example.com/guide" } }]
        },
        { "type": "text", "text": "." }
      ]
    }
  ]
}
```

## Block nodes

| Node | Content | Attributes |
| --- | --- | --- |
| `paragraph` | inline nodes | none |
| `heading` | inline nodes | `level`: `2`, `3` or `4` |
| `blockquote` | block nodes | none |
| `bulletList` | `listItem` nodes | none |
| `orderedList` | `listItem` nodes | `start`: first number, default `1` |
| `listItem` | block nodes | none |
| `image` | none | `media`, `alt`, `caption` (see [Images](#images)) |
| `table` | `tableRow` nodes (see [Tables](#tables)) | `caption`, where the table allows one |
| `record` | none | `type`, `id` (see [Record cards](#record-cards)) |
| `embed` | none | see [Embeds](#embeds) |

The validator restricts where each node may appear, and reports the path of the first
node that breaks a rule.

## Inline nodes

| Node | Notes |
| --- | --- |
| `text` | A string. Carries at most three marks. |
| `hardBreak` | A line break inside a paragraph. |

Marks on a `text` node:

| Mark | Attributes | Renders as |
| --- | --- | --- |
| `bold` | none | `<strong>` |
| `italic` | none | `<em>` |
| `link` | `href` | `<a href>` |

### Links

A link's `href` can be:

- an absolute `http` or `https` URL,
- a path starting with a single `/`, such as `/guides/harbour`,
- or a fragment starting with `#`, such as `#notes`.

The address may not contain whitespace or control characters, and may not be longer
than 2 048 characters. `javascript:`, `mailto:` and other schemes are rejected.
Inside table cells, links are allowed only when the table's `cells` option includes
`link`.

## Limits

| Limit | Value |
| --- | --- |
| Nesting depth | 16 levels |
| Nodes per document | 2 048 |
| Characters per text node | 100 000 |
| Link address | 2 048 characters |
| Image alt text | 1 000 characters |
| Image caption and table caption | 500 characters |
| Record cards | 50 |
| Table rows | 100, or the field's `max_rows` |
| Table columns | 20, or the field's `max_columns` |

An attribute that is not listed for a node is rejected. Stored content therefore
never carries markup through an attribute.

## Images

An `image` node points at a media item. It stores a reference, not the file.

| Attribute | Meaning |
| --- | --- |
| `media` | ID of an image media record. Required. |
| `alt` | Alternative text for this use. Optional. |
| `caption` | Caption shown with the image. Optional. |

Images may appear in document blocks, and in table cells when the table's `cells`
option includes `image`. A media item that a record still references cannot be deleted
until the reference is removed. In API responses, the reference resolves to the asset
object described in [Media and Murklet](@/developer-guide/media-and-murklet.md#consuming-media-and-blur-in-loading).

In the editor, **Insert image** opens the image picker. Choose an existing image or
upload one. **Update image** appears when the cursor is on an image.

## Record cards

A `record` node places another record between two paragraphs: a product, an author, an
event, another article, or an item copied from an
[external source](@/developer-guide/external-sources.md). The field lists the types it
accepts. Without `records`, cards are refused.

```yaml
body:
  type: richtext
  records: [starships, authors]
```

The node stores a reference, not a copy, so a changed name appears in every article:

```json
{ "type": "record", "attrs": { "type": "starships", "id": "9f2c…" } }
```

A card may appear wherever an embed may, and not in table cells. The record must exist when
the article is saved, and cannot be deleted while a card uses it. `references_id` finds the
articles that use a record.

Ask for the records together with the article:

```sh
curl "http://127.0.0.1:3000/api/v1/content/articles/by-slug/fast-ships?expand=body"
```

`_expanded.body` lists the published records, each once. Match a card to its record by `id`:

```js
const records = new Map((article._expanded?.body ?? []).map(record => [record.id, record]));

function renderCard(node) {
  const record = records.get(node.attrs.id);
  return record ? productCard(record.data) : ''; // not published: show nothing
}
```

A record that is unpublished or withdrawn is missing from `_expanded`, while its card stays
in the document. Skip a card without a record. It returns when the record is published
again. Cards inside an expanded record are not followed.

Add `records` to a field only after your frontend handles the `record` node. The
`rich_text` template filter writes the record's label in
`<p data-record-type="…" data-record="…">`, and the Markdown output writes it in bold. Both
leave out records that are not published, also in a draft preview.

In the editor, **Record** opens a search over the accepted types. The card shows the label,
the type, and a thumbnail when the type has an `image` field with a library image. It is
marked when the record is not published or was withdrawn by its source. Names of records in
cards are not added to the article's search text.

## Tables

Tables appear in two places: inside `richtext`, and as the standalone `table` field
type ([Field types](@/developer-guide/field-types.md#table)).

Cells contain paragraphs, and images where allowed. A cell accepts these attributes:

| Attribute | Meaning |
| --- | --- |
| `colspan` | Columns the cell spans. Default `1`. |
| `rowspan` | Rows the cell spans. Default `1`. |

In the editor, a new table is 3 by 3 with a header row. The table toolbar adds and
removes rows and columns, toggles a header row or column, merges and splits cells,
and edits the caption. Limits set on the field are enforced while editing.

GraphQL's `tableGrid` query expands merged cells into a rectangular grid, returning
one slot per position with `row`, `cell`, `origin` and `header` flags. Use it when your
frontend draws the table as a grid.

## Embeds

An `embed` node holds a reference to an external video or post. It stores the
provider's data, not the provider's content.

| Attribute | Meaning |
| --- | --- |
| `provider` | Required. See the table below. |
| `url` | Required. The canonical link. |
| `id`, `hash` | The provider's identifier, and for Vimeo the unlisted-video hash, where it has one. |
| `title`, `author`, `thumbnail`, `width`, `height` | Provider metadata, filled in by the editor's lookup. |
| `text` | Post text, for social posts. |
| `caption` | Caption shown with the embed. |

Attributes outside this list are rejected. Raw HTML is never accepted.

| Kind | Providers |
| --- | --- |
| Video | `youtube`, `vimeo`, `dailymotion` |
| Post | `x`, `bluesky`, `mastodon` |

A Mastodon link is accepted only when its host appears in `MASTODON_INSTANCES`, a
comma-separated allowlist of hostnames. Other hosts are rejected.

### Lookup in the editor

**Insert embed** takes a link and fetches the provider's metadata through
`/admin/embed-lookup`. The lookup runs only from the editor. It is never performed when
a record is read through the API. The result is stored in the node, and the editor
shows a preview card before you insert it.

### Rendering

The editor and Seder's server-side renderer show an embed as a card: a thumbnail when
the provider supplies one, the title, the author and the provider name, and the
caption. The card does not link by itself, and no iframe or script is inserted.
The thumbnail is the only request a page makes to the provider's image host, and only
when the card has one. Your frontend can add its own player or link.

## Editing

The rich text toolbar offers:

| Control | Shortcut | Effect |
| --- | --- | --- |
| Heading | | Paragraph, or heading level 2, 3 or 4. |
| Bold, italic | | Toggle the mark. |
| Link | `Mod-K` | Set or remove a link on the selection. Enter applies. |
| Bullet list, numbered list, quote | | Toggle the block. |
| Table | | Insert a 3 by 3 table. |
| Image, record, embed | | Insert, replace or remove the node. **Record** appears when the field has `records`. |
| Move block up or down | `Alt-↑`, `Alt-↓` | Reorder top-level blocks. |
| Undo, redo | | History. |

Keyboard shortcuts for save and publish are listed in [Workspace](@/user-guide/workspace.md#keyboard).

## Responses

REST and GraphQL return the document exactly as stored. A `richtext` field marked
`searchable` contributes its flattened text to the full-text index. Image,
record and embed references are returned as stored; `?expand=` adds the records, and you
resolve media through the asset objects that the record already includes.
