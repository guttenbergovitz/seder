# ADR 0104: Navigation menus as one tree

- **Status:** Accepted
- **Date:** 2026-12-28
- **Supersedes:** [ADR 0011](0011-navigation.md)

## Context

Most sites need several menus: a main one, a footer, a help section. An item
points to a record, to an address the editor types, or to nothing, because it
only groups the items below it. Every item can have items below it, whether or
not it is a link itself.

ADR 0011 accepted menus as records, one for each item, but was not built.
Today's fields are a poor substitute: a `relation` points to one type, a `url`
refuses `/contact`, and labels inside a `collection` cannot be translated.

The [research](../research/navigation.md) compares other systems. All of those
with nested menus offer the same three kinds of item. They differ in storage:
one row for each item, or one tree for each menu.

## Options considered

### Option A: a `menu` field that holds the whole tree

- Benefits: a menu has one draft, one publication and one history; a cycle or
  an orphan cannot exist; permissions, approval, scheduling, export and the
  record editor work as they do for any record.
- Costs and risks: a new field type and a tree editor. Two people who edit one
  menu get the usual revision conflict.

### Option B: one record for each item (ADR 0011)

- Benefits: an item is an ordinary record with ordinary fields.
- Costs and risks: moving a branch writes many records, and a site can receive
  half of a rebuilt menu. Order, cycles and depth need their own checks.

### Option C: a new top-level `menus:` section

- Benefits: the shortest declaration.
- Costs and risks: permissions, revisions, publication, export and the admin
  would each have to learn a new kind of thing, although a singleton already
  has all of them.

## Decision

Option A.

**Schema.** A site declares as many menus as it needs, usually one singleton
for each:

```yaml
singletons:
  main_menu:
    name: Main menu
    singular_name: Main menu
    fields:
      items:
        type: menu
        records: [pages, articles, categories]
        max_depth: 3
```

`records` lists the types an item may point to, with the rules of rich text
cards ([ADR 0103](0103-record-cards-in-rich-text.md)). `max_depth` is 1 to 5
and defaults to 3. A menu holds at most 200 items. The field also works in a
collection, for example when every campaign has its own menu.

**Stored item.** The value is a list of items:

```json
{
  "label": { "en": "Offer", "de": "Angebot" },
  "record": { "type": "pages", "id": "<record id>" },
  "locales": { "except": ["pl"] },
  "children": []
}
```

- An item has `record`, or `url`, or neither. Without both it is a heading.
- `url` accepts `http`, `https`, `mailto` and `tel` addresses, a path such as
  `/contact`, and a fragment such as `#prices`. Everything else is refused,
  including `javascript:` and addresses that start with `//`.
- `new_tab: true` is optional and allowed only with a link.
- `label` is a text for every language, or a map from language to text. A
  missing language follows the configured fallback chain. An item with `record`
  and nothing below it may leave the label out, and then shows the record's
  label. Every other item needs one in the default language.
- Unknown keys are refused.

**Languages.** All languages share one tree. An item can carry an explicit
exception: `only` lists the languages that show it, `except` those that do not.
It cannot have both, and the names must be configured languages. An item
without `locales` also appears in languages that are added later. A hidden item
hides everything below it. The `menu` field itself therefore cannot be
`localized`.

**API.** The document is returned as stored. `?expand=items` adds the finished
tree for the requested language to `_expanded.items`:

```json
[
  { "kind": "record", "label": "Angebot",
    "record": { "type": "pages", "id": "…", "slug": "angebot" }, "children": [] },
  { "kind": "heading", "label": "Firma", "children": [
    { "kind": "url", "label": "Karriere", "url": "https://jobs.example.com",
      "new_tab": true, "children": [] }
  ] }
]
```

Seder does not know the addresses of a site, so an item gives the type and slug
of its record and the site builds the link. Expanded reads already compute
their `ETag` from the body, so a renamed or unpublished page changes the
answer although the menu's revision stays the same.

**Records that are not public.** An item whose record is not public in the
requested language is left out. If it has visible items below it, it stays as a
heading under its own label, so that withdrawing one page does not remove five
others. A heading with no visible items is left out. Everything returns when
the record is published again.

**References.** Items join the shared reference check. Saving requires an
existing record of a listed type, `references_id` finds the menu, and a record
used in a menu cannot be deleted.

**Editor.** A tree with a form for the selected item. Buttons move an item up,
down, in and out, and work with the keyboard. Dragging uses the same
operations and follows as a separate step. The tree marks items whose record is
not public, and items limited to some languages. A language switch shows the
menu as that language will see it.

## Consequences

- A changed slug or title never breaks a menu.
- One path cannot differ between languages. Two items, each with `only`, do
  that.
- Languages with an entirely different menu should get a singleton of their
  own instead of many exceptions.
- GraphQL returns the stored value. A finished tree in GraphQL can follow.
- Static sites must rebuild when a linked page changes. The build manifest
  lists the menu's references, as it does for relations.
- Lowering `max_depth` or removing a type from `records` does not rewrite
  stored menus. An affected menu is refused at its next save, and `seder
  verify` reports it.
- An earlier release refuses a schema with a `menu` field.

## Not included

- Items that list records by themselves, such as every category.
- Icons, images and other extra fields for an item.
- Items shown only to some visitors.
