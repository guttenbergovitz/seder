# References to external data (PIM, shop, DAM)

Research date: 2026-12-28. The question: how do other CMSes let an editor pick
an item that lives elsewhere (a product in a PIM, for example), in a field or
inside rich text, and what should Seder do?

This is desk research from vendor documentation. Nothing was tried hands-on.
It records options and a recommendation, not a decision.

## Summary

No product examined connects to an arbitrary PIM without somebody writing
code. They differ in where that code lives:

1. **Editor plugin.** JavaScript in the admin draws the picker
   (Sanity, Storyblok, Builder.io, Payload, Directus, Strapi).
2. **Endpoint contract.** You expose a small API in the shape the CMS asks
   for and the CMS draws the picker (Prismic, Contentful in part).
3. **Sync.** Products are copied into the CMS as ordinary content
   (Sanity Connect for Shopify).
4. **Federation.** The CMS resolves remote data when content is queried
   (Hygraph, Contentful).

**Recommendation: treat external products as ordinary Seder records owned by
their source, not as a new kind of reference.** The operator chooses per source
whether Seder copies everything or searches live; a picked item becomes a record
either way. Rich text should be able to reference any record. The proposed design
is [ADR 0102](../adr/0102-external-sources.md).

An earlier draft of this report recommended storing an ID and a snapshot inside
each article. [Why that changed](#why-not-a-snapshot-inside-the-article) is
explained below.

## Comparison

| CMS | How an editor picks | Code you write | Stored | In rich text |
|---|---|---|---|---|
| Sanity | Custom input, or synced documents | React plugin or sync function | Whatever the plugin saves; a reference when synced | Yes: Portable Text takes custom block and inline objects |
| Builder.io | Searchable list from a commerce plugin | Adapter: `search`, `findById`, `findByHandle`, `getRequestObject` | ID, handle or request object | Not documented on the pages read |
| Contentful | Native external references: reference field with search | `resources.search` and `resources.lookup` functions on Contentful | `ResourceLink` | Embedded resource block is documented only for entries in another space |
| Prismic | Built-in catalogue picker | An endpoint (pulled every 30 minutes) or push | Item's `blob`, a snapshot | Not documented |
| Storyblok | Field plugin in an iframe; official Shopify and others | Plugin bundle, unless an official one fits | Subset of the product with its `id` | Not documented |
| Hygraph | Picker apps for Akeneo and Shopify; Akeneo has text and dropdown filters | None for those two; remote source and types otherwise | Not stated for the apps; remote fields resolve at query time | Not documented |
| Drupal | External Entities module: remote items behave like local content | Field mapping | Nothing local; "virtual" entities | Not documented |
| Payload | You build it | Blocks and inline blocks with custom React components | Block fields | Yes: block and inline |
| Directus | No native external reference found | Extension with a proxy endpoint, or sync | Up to the extension | Third-party extensions |
| Strapi | Community plugins | Custom field plugin | An existing Strapi type | Not checked |

### Details worth copying

- **Prismic** items are `{id, title, description, image_url, blob}`, returned
  as `{results_size, results}` with at most 50 per page and a `page`
  parameter. The catalogue holds up to 100,000 items. Prismic indexes the whole
  catalogue itself, so search does not reach your API.
- **Storyblok** deliberately stores only part of the product, "only intended
  as a reference". The site reads `items[].id` and asks the shop for live data.
- **Builder.io** takes credentials as plugin settings; its adapter is four
  small functions. Its README shows them by example, without type signatures.
- **Akeneo**, according to Hygraph's integration page, does not support partial
  strings in its API. Autocomplete straight against such a PIM cannot work; it
  needs a copy or an index somewhere.
- **Sanity Connect** gives each product a predictable document ID built from the
  shop's ID, so repeated syncs update instead of duplicating. The shop's fields
  are overwritten on each sync.
- **Sanity** names the trade-off: an input plugin is quick but the copied data
  goes stale; a sync keeps one query and visible data but needs infrastructure.
  Sanity Connect also runs a daily reconciliation to catch missed webhooks.

### Not verified

The Strapi plugins come from search results, not from pages read in full.
Contentful's function payloads were not on the pages read. "Not documented"
means the pages read did not say, not that the product cannot do it.

## What Seder has today

| Need | State |
|---|---|
| Pick a product in a field, with autocomplete | Works: `relation` with the ADR 0042 combobox |
| Thumbnail in the picker | Media only |
| Filters chosen by the editor | No; a relation can declare fixed ones (ADR 0062) |
| Product in rich text | No. Nodes are paragraphs, headings, quotes, lists, images, tables and embeds; inline content is text and hard breaks |
| Link from rich text to another record | No, only a typed address |
| Product data in the API response | Works: `?expand=` in REST for relation fields |
| "Where is this product used?" | Works for relation fields: `references_id` (ADR 0059) |
| Protection from deleting a used product | Works (ADR 0040) |
| Fields editors cannot change | Per-role `readonly` (ADR 0078) |
| Write by the PIM's own ID | No. `PUT` needs Seder's ID and returns `404` for an unknown one |

**Catalogue size.** The picker reads drafts in pages until it has enough
matches, so a search without a match reads the whole type. Measured on
v0.60.1, SQLite, records of about 1 KB, local machine, median of five requests:

| Records | Common word | One match or none |
|---|---|---|
| 10,000 | 1 ms | 18 ms |
| 50,000 | 3 ms | 79 ms |

PostgreSQL, larger records and concurrent editors were not measured. A restart
with 50,000 records takes about 2.6 s, plus 23 s of background indexing
(ADR 0101).

## Why not a snapshot inside the article

Storing `{source, id, snapshot}` in each article looks smaller, but it creates a
second kind of reference beside relations:

- Ten articles about one shoe hold ten copies that age separately. Refreshing
  them means rewriting ten articles and their revisions.
- Usage lookup, deletion protection, `?expand=`, permissions and webhooks would
  all need a second implementation.
- Editors cannot add their own text or a better photo to the product.

Its one real advantage is that nothing has to be copied in advance. Importing an
item when it is picked (step 3) has the same advantage without these costs.

## Proposal

### Step 1: references to records in rich text

Two nodes, a block card and an inline link, that store the type and ID of any
record. The picker gains a thumbnail and a second line of text.

This is useful without any PIM: an article can link to another article and
survive a changed slug. Rich text already reports its media references to the
shared reference check, so record references would join usage lookup and deletion
protection through the same place.

### Step 2: sources that Seder copies

The operator declares an address, a frequency and a field map. Seder fetches the
list itself, because a PIM may offer nothing but a readable API. Mapped fields
belong to the source; other fields on the same product stay editorial. A product
that disappears from the source is unpublished and announced, not deleted.

### Step 3: sources searched live

The same declaration with `mode: live`. Seder proxies search to the source, and
picking an item creates or updates its record. It suits catalogues too large to
copy and needs a source with good search.

### In every step

Price and stock stay in the source. Sites ask for them by the product's external
ID, as Storyblok recommends. A copied price is wrong sooner or later.

## Costs and risks

- Steps 1 and 2 are useful separately; step 3 builds on step 2.
- A synced title changes in published articles without a review. That is usually
  wanted for products, but it is a decision.
- An imported product must be published, or public responses will not include it.
- Every synced change creates a revision and may fire a webhook, so a sync must
  skip unchanged items.
- Rich text gains nodes that every consumer has to render: the HTML and Markdown
  output, GraphQL clients and site themes.

## Rejected

- **Editor plugins.** A plugin API to version, third-party code in the admin and
  a user interface to write for every integration.
- **Resolving at delivery.** The PIM's latency and outages become Seder's.

## Open questions

1. What does the first PIM's list response look like, and does a field map
   cover it?
2. How many products are there? Up to about 50,000 a copy looks fine.
3. Do editors need to filter by category or brand, or is search enough?
4. Is a product inside a sentence needed at once, or are cards enough at first?
5. May a synced change appear in published articles without a review?

## Sources

- Sanity: [integrating external data](https://www.sanity.io/docs/developer-guides/integrating-external-data),
  [Sanity Connect for Shopify](https://www.sanity.io/docs/apis-and-sdks/sanity-connect-for-shopify),
  [inline blocks](https://www.sanity.io/docs/developer-guides/add-inline-blocks-to-portable-text-editor)
- Builder.io: [e-commerce inputs](https://www.builder.io/c/docs/plugins-ecom-component-inputs),
  [commerce plugin tools README](https://unpkg.com/@builder.io/commerce-plugin-tools/README.md)
- Contentful: [native external references tutorial](https://www.contentful.com/developers/docs/extensibility/app-framework/native-external-references-example-tutorial/),
  [rich text](https://www.contentful.com/developers/docs/concepts/rich-text/)
- Prismic: [integration field](https://prismic.io/docs/fields/integration)
- Storyblok: [field plugins](https://www.storyblok.com/docs/plugins/field-plugins),
  [e-commerce](https://www.storyblok.com/docs/concepts/e-commerce),
  [fields](https://www.storyblok.com/docs/concepts/fields)
- Hygraph: [remote data](https://hygraph.com/docs/developer-guides/remote-data/overview),
  [Akeneo](https://hygraph.com/docs/integrations/connect-akeneo),
  [Shopify](https://hygraph.com/docs/integrations/connect-shopify)
- Drupal: [External Entities](https://www.drupal.org/project/external_entities)
- Payload: [rich text blocks](https://payloadcms.com/docs/rich-text/blocks)
- Directus: [relationships](https://directus.com/docs/guides/data-model/relationships),
  [proxy endpoint](https://directus.com/docs/tutorials/extensions/proxy-an-external-api-in-a-custom-endpoint-extension)
- Strapi: [custom fields](https://docs.strapi.io/dev-docs/custom-fields)
