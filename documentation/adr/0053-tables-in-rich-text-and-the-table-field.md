# ADR 0053: Tables in rich text and the table field

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Editors need tables in body text and as standalone content, such as price
lists or comparisons. Rich text ([ADR 0041](0041-text-only-rich-text.md),
[ADR 0051](0051-images-in-rich-text.md)) has no table node, and the
registry has no table field. Drupal's Ultimate Table Field stores rows and
columns with pluggable cell kinds; editors in Drupal, Directus, Payload and
Sanity offer tables through their rich text editors or plugins. Merged
cells are not needed yet, but stored tables must not need migrating when
they are enabled.

Tables with fixed, typed columns are a different need: a `collection`
already stores them with per-column validation and only lacks a grid view.

## Options considered

### A separate table field with its own value shape

- Benefits: a simple rows-and-columns array.
- Costs and risks: two table formats, validators, renderers and editors,
  and a second migration when merged cells arrive.

### One table node shared by rich text and a table field

- Benefits: one validator, renderer and editor; the format of
  `prosemirror-tables`, which Tiptap uses, already models merged cells.
- Costs and risks: the nested JSON is less convenient for API consumers
  than a plain grid.

## Decision

Rich text gains a block `table` node, and a new `table` field type stores
one such node. The format follows `prosemirror-tables`:

- `table` has optional `attrs.caption` (plain text, at most 500 characters)
  and 1 to 100 `tableRow` children.
- A `tableRow` has 1 to 20 cells.
- A cell is `tableCell` or `tableHeader` with `attrs.colspan` and
  `attrs.rowspan`, both defaulting to 1, and one or more children.
- Cell children are paragraphs and, where allowed, image nodes. Tables do
  not nest.

Validation computes grid occupancy with spans: every row must cover the
same number of columns, and cells must not overlap. Spans above 1 are
rejected until merging is enabled; enabling it relaxes this limit only, so
stored tables stay valid. The renderer escapes all text, emits `colspan`
and `rowspan` above 1, renders the caption as `<caption>`, and gives header
cells `scope="col"` in the first row and `scope="row"` in the first column.
Images in cells follow the reference rules of ADR 0051.

The `table` field accepts `cells` (a list of `text`, `link` and `image`;
default `[text, link]`), `header` (`none`, `row`, `column` or `both`;
default `row`), `max_rows` (1 to 100), `max_columns` (1 to 20) and
`caption` (boolean, default `false`). `text` allows paragraphs with bold
and italic, `link` adds the link mark and `image` adds image nodes. In rich
text, cells allow all three. A file cell kind can follow as another
allowed child.

The editor uses Tiptap's table extension with cell content restricted to
the allowed nodes; merge and split commands stay hidden. A table is part
of its document or field value for localisation, like other rich text.

## Consequences

- `collection` grids (`admin: {display: table}`) and merged cells, with a
  GraphQL helper that expands a table into a rectangular grid, are separate
  increments.
- API consumers read tables as a JSON tree.
- Column widths are not stored; themes decide presentation.
