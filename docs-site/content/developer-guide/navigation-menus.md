+++
title = "Navigation menus"
description = "Declare menus with the menu field: links to records, addresses and headings, one tree for all languages with exceptions, and the finished tree that the API returns."
weight = 4
+++

A `menu` field holds a whole navigation menu: a tree of links and headings that editors arrange in
the admin. Every item links to a record, to an address, or to nothing, when it only groups the
items below it.

## Declare a menu

Use a [singleton](@/developer-guide/content-modelling.md#singletons) for each menu of the site.
There is no limit on their number:

```yaml
singletons:
  main_menu:
    name: Main menu
    singular_name: Main menu
    fields:
      items: {type: menu, records: [pages, articles], max_depth: 3}
  footer_menu:
    name: Footer
    singular_name: Footer
    fields:
      items: {type: menu, records: [pages], max_depth: 1}
```

`records` lists the types an item may link to, and `max_depth` the number of levels. The field
also works in a collection, for example when every campaign page has its own menu. A menu has
drafts, a history, permissions and scheduled publication, like any other record.

## Stored items

```json
[
  { "record": { "type": "pages", "id": "9f2c…" } },
  { "label": { "en": "Company", "de": "Firma" }, "children": [
    { "label": "Careers", "url": "https://jobs.example.com", "new_tab": true },
    { "label": "Impressum", "url": "/impressum", "locales": { "only": ["de"] } }
  ] }
]
```

[Field types](@/developer-guide/field-types.md#menu) lists every key with its rules.

A record in a menu must exist when the menu is saved, and cannot be deleted while the menu uses
it. `references_id` finds the menus that use a record.

## Languages

All languages share one tree.

- `label` is one text for every language, or an object with a text for each. A missing language
  follows the [fallback chain](@/developer-guide/localisation-architecture.md).
- An item that links to a record and has no items below it may leave the label out. It then shows the
  record's own label in the requested language.
- `locales` makes an exception: `{"only": ["de"]}` shows the item in those languages, and
  `{"except": ["pl"]}` in all others. A hidden item hides everything below it. An item without
  `locales` also appears in languages you add later.

When one language needs an entirely different menu, give it a singleton of its own.

## The finished menu

Ask for the expanded field and the language:

```sh
curl "http://127.0.0.1:3000/api/v1/singletons/main_menu?expand=items&locale=de"
```

`data.items` stays as stored. `_expanded.items` is ready to render: labels are plain texts, and
items hidden in the language are gone.

```json
[
  { "kind": "record", "label": "Angebot",
    "record": { "type": "pages", "id": "9f2c…", "slug": "angebot" }, "children": [] },
  { "kind": "heading", "label": "Firma", "children": [
    { "kind": "url", "label": "Careers", "url": "https://jobs.example.com", "new_tab": true, "children": [] },
    { "kind": "url", "label": "Impressum", "url": "/impressum", "children": [] }
  ] }
]
```

Seder does not know the addresses of your site, so an item gives the type and slug of its record
and your frontend builds the link:

```js
const paths = { pages: slug => `/${slug}`, articles: slug => `/articles/${slug}` };

function renderItems(items) {
  if (!items.length) return '';
  return `<ul>${items.map(item => {
    const href = item.kind === 'record' ? paths[item.record.type](item.record.slug) : item.url;
    const target = item.new_tab ? ' target="_blank" rel="noopener"' : '';
    const label = escapeHtml(item.label);
    const text = href ? `<a href="${escapeHtml(href)}"${target}>${label}</a>` : `<span>${label}</span>`;
    return `<li>${text}${renderItems(item.children)}</li>`;
  }).join('')}</ul>`;
}
```

`slug` is missing when the type has no `slug` field. `seder codegen ts` describes the finished item as
`SederMenuEntry`.

## Records that are not published

An item whose record is not public in the requested language is left out. If it has other visible
items below it, it stays as a heading, so withdrawing one page does not remove the rest of the
branch. A heading with nothing left below it is left out too. Everything returns when the record
is published again.

The `ETag` of an expanded read follows the content that is sent. A cached menu therefore changes when a
linked page is renamed or withdrawn, although nobody edited the menu. A static site must rebuild
in that case. The build manifest lists the records each menu refers to.

GraphQL returns the stored items only.
