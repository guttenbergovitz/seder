# Content field comparison

This comparison uses Seder 0.9.0 as implemented on `develop` at
`e54ac487547273be236f84c43a3180c44e77c`, with Bolt CMS 5.2 as the baseline.
Directus, Sanity and Payload use their official documentation as available
on 2026-12-13. Drupal uses the 11.x Field API, with contributed modules
identified separately. The comparison covers authoring and stored values.
Product-specific syntax and extension APIs are outside its scope.

## What Seder has

The registry implements 12 field kinds: `text`, `textarea`, `select`,
`slug`, `date`, `datetime`, `number`, `integer`, `boolean`, `set`,
`collection` and `relation`. The current `select` stores a single string
from an ordered option map. A `set` is one object, a `collection` is an
ordered array of objects sharing one shape, and a `relation` targets one
declared record type with single or multiple IDs. The editor uses JSON
textareas for sets and multi-value relations. The `slug` field supports
generation and manual override, while public rendering uses record IDs.
Numbers use binary floating-point comparisons and datetimes are normalised
to UTC. See the [current YAML reference](../reference/contenttypes-yaml.md),
[admin architecture](../architecture/05-admin.md) and
[publishing scalar ADR](../adr/0032-publishing-scalar-fields.md).

## Bolt 5.2 baseline

Bolt's documented field list includes editor choices and features delivered
by extensions. Its 5.2.0 core at commit
`17d1ee1eba52d39b88010bbd728c1c4b8c910782` contains a `BlockField` class, but
the reviewed source and documentation do not establish a separate supported
block editor. The documented `collection` is the useful comparison. It lets
editors add, repeat and reorder named sub-fields with different types in one
sequence. A sub-field can itself be a `set`, which allows a choice of grouped
components. Seder's `collection` repeats one shape, so the proposed Seder
`block` would close the mixed-content authoring gap without changing the
existing collection value shape. The pinned editor template passes the saved
entries and the configured field templates separately to the collection
control. See the [Bolt field index](https://docs.boltcms.io/5.2/fields),
[pinned class source](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/src/Entity/Field/BlockField.php),
[pinned collection editor](https://github.com/bolt/core/blob/17d1ee1eba52d39b88010bbd728c1c4b8c910782/templates/_partials/fields/collection.html.twig#L12-L31),
[collection reference](https://docs.boltcms.io/5.2/fields/collection),
[set reference](https://docs.boltcms.io/5.2/fields/set) and
[proposed ADR 0033](../adr/0033-typed-block-field.md).

| Bolt 5.2 capability | Seder status | Difference |
| --- | --- | --- |
| `text`, `textarea`, `checkbox`, `set` | Comparable base values | Seder calls the boolean field `boolean`. Its set editor uses JSON. [Bolt field index](https://docs.boltcms.io/5.2/fields) |
| `date` and `number` modes | Comparable base values | Seder separates dates from UTC datetimes and integers from general numbers. Bolt also has a browser input step option. [Date](https://docs.boltcms.io/5.2/fields/date), [Number](https://docs.boltcms.io/5.2/fields/number) |
| `select` | Partial | Bolt also supports multiple selections, sortable values and options sourced from records. Seder has static single selection. [Select](https://docs.boltcms.io/5.2/fields/select) |
| `slug` | Partial | Both have slug fields. Bolt uses the result for public links. Seder writes an ordinary field value and has no slug uniqueness or routing contract. [Slug](https://docs.boltcms.io/5.2/fields/slug), [Routing](https://docs.boltcms.io/5.2/routing) |
| `collection` | Partial | Bolt mixes named, typed sub-fields. Seder repeats one field group. [Collection](https://docs.boltcms.io/5.2/fields/collection) |
| `email` | Missing | Seder text lacks an email-specific editor and value contract. [Email](https://docs.boltcms.io/5.2/fields/email) |
| `markdown`, `html`, Article and Redactor | Missing | Seder has plain multiline text. Bolt's Article and Redactor are bundled extensions with their own editing interfaces. [Markdown](https://docs.boltcms.io/5.2/fields/markdown), [HTML](https://docs.boltcms.io/5.2/fields/html), [Article](https://docs.boltcms.io/5.2/fields/article), [Redactor](https://docs.boltcms.io/5.2/fields/redactor) |
| `image`, `file`, `imagelist`, `filelist` | Missing | Seder lacks managed assets and their editor. Bolt supports single and multiple assets. Its image list can carry per-entry text. [Image](https://docs.boltcms.io/5.2/fields/image), [File](https://docs.boltcms.io/5.2/fields/file), [Image list](https://docs.boltcms.io/5.2/fields/imagelist), [File list](https://docs.boltcms.io/5.2/fields/filelist) |
| `embed` | Partial | `video` covers YouTube, Vimeo and Dailymotion with oEmbed metadata ([ADR 0056](../adr/0056-video-field-and-rich-text-embeds.md)); rich text also embeds X and Bluesky posts and Google Maps and OpenStreetMap maps. Bolt resolves oEmbed providers and exposes embed metadata. [Embed](https://docs.boltcms.io/5.2/fields/embed) |
| `data`, `hidden` | Missing | Bolt's data field displays externally supplied JSON read-only. Its hidden field gives configuration a way to supply a constant used in templates. These are different requirements from editable JSON or hiding a normal editor input. [Data](https://docs.boltcms.io/5.2/fields/data), [Hidden](https://docs.boltcms.io/5.2/fields/hidden) |
| `templateselect` | Missing | Bolt chooses from templates in the theme. Seder currently configures one public record template. [Templateselect](https://docs.boltcms.io/5.2/fields/templateselect) |
| Relations and taxonomy | Separate capability | Bolt defines relations and taxonomy at content-type level. Seder already has a typed relation field, with fuller editor, query and taxonomy work planned. [Relationships](https://docs.boltcms.io/5.2/contenttypes/relationships), [Taxonomies](https://docs.boltcms.io/5.2/contenttypes/taxonomies), [Seder roadmap](../ROADMAP.md) |

## Comparison with Directus, Drupal, Sanity and Payload

| System | Scalars and choice | Structured content and relationships | Rich content and media |
| --- | --- | --- | --- |
| **Directus** | Separates database-mapped field types from editor interfaces. Lists decimal, time, JSON, CSV and geometry types. Multiple selection and slugifying are interface capabilities. [Types](https://directus.com/docs/guides/data-model/fields), [Interfaces](https://directus.com/docs/guides/data-model/interfaces) | Repeater edits a JSON array of objects. Block Editor assembles inline content such as text and images in a JSON field. The separate many-to-any Builder links records from different collections; those records retain their own identity. [Interfaces](https://directus.com/docs/guides/data-model/interfaces), [Relationships](https://directus.com/docs/guides/data-model/relationships) | Markdown and WYSIWYG are editor interfaces. File and Files interfaces select assets from the file library. [Interfaces](https://directus.com/docs/guides/data-model/interfaces) |
| **Drupal 11** | Field types, editor widgets, display formatters and storage are separate. Core provides exact decimal and a link value with a URI and title. Field storage defines cardinality. [Field API](https://api.drupal.org/api/drupal/core%21modules%21field%21field.api.php/group/field_types/11.x), [Decimal](https://api.drupal.org/api/drupal/core%21lib%21Drupal%21Core%21Field%21Plugin%21Field%21FieldType%21DecimalItem.php/class/DecimalItem/11.x), [Link](https://api.drupal.org/api/drupal/core%21modules%21link%21src%21Plugin%21Field%21FieldType%21LinkItem.php/class/LinkItem/11.x), [Cardinality](https://api.drupal.org/api/drupal/core%21lib%21Drupal%21Core%21Field%21FieldStorageDefinitionInterface.php/interface/FieldStorageDefinitionInterface/11.x) | Core offers entity references. Contributed Paragraphs lets editors select and reorder distinct paragraph types through an entity-reference-style field. [Core field types](https://api.drupal.org/api/drupal/namespace/Drupal%21Core%21Field%21Plugin%21Field%21FieldType/11.x), [Paragraphs](https://www.drupal.org/project/paragraphs) | Formatted text uses text formats and filters for output. Core Media manages reusable, fieldable media entities. [Text formats](https://www.drupal.org/docs/user_guide/en/structure-text-formats.html), [Media](https://www.drupal.org/docs/8/core/modules/media/overview) |
| **Sanity** | Separates single- and multiline strings and includes email, URL, slug and geopoint schema types. Static choices are options on a string or number, or on an array for multiple values. Studio validation rules do not automatically run on API writes. [Schema types](https://www.sanity.io/docs/studio/schema-types), [String choices](https://www.sanity.io/docs/studio/string-type), [Validation](https://www.sanity.io/docs/studio/validation) | Inline objects and arrays support named variants. References point to documents and can allow multiple target types. Directly nested arrays and arrays mixing primitive and object values are restricted. [Arrays](https://www.sanity.io/docs/studio/array-type), [References](https://www.sanity.io/docs/studio/reference-type) | Portable Text is structured rich text and can include custom object blocks. Image and file schema types use assets. [Portable Text](https://www.sanity.io/docs/studio/portable-text-editor-configuration), [Schema introduction](https://www.sanity.io/docs/apis-and-sdks/introduction-to-schemas) |
| **Payload CMS** | Offers number, date, editable JSON, email and point fields, radio and single/multiple selects. The slug helper builds on text. Some fields are admin layout controls. [Field overview](https://payloadcms.com/docs/fields/overview), [Select](https://payloadcms.com/docs/fields/select), [Text and slug](https://payloadcms.com/docs/fields/text) | Group holds nested fields, Array repeats one shape, and Blocks holds named variants whose stored discriminator is `blockType`. Relationship supports several target collections and Join exposes the inverse relation. [Group](https://payloadcms.com/docs/fields/group), [Array](https://payloadcms.com/docs/fields/array), [Blocks](https://payloadcms.com/docs/fields/blocks), [Relationship](https://payloadcms.com/docs/fields/relationship), [Join](https://payloadcms.com/docs/fields/join) | Rich text is stored as structured JSON. Upload relates to an upload-enabled collection and supports multiple assets. [Rich text](https://payloadcms.com/docs/fields/rich-text), [Upload](https://payloadcms.com/docs/fields/upload) |

## Proposed scope for Seder

1. **Start with constrained choices and links.** Add validated email and
   URL values. URL is a peer capability in Drupal and Sanity, outside the
   standalone Bolt 5.2 core field list. Extend static selects for multiple
   values while keeping the existing single-select JSON shape. Define order,
   duplicates and item limits in the contract before implementation. Dynamic
   choices sourced from records belong with relationship editing and its
   integrity rules. [Drupal Link](https://api.drupal.org/api/drupal/core%21modules%21link%21src%21Plugin%21Field%21FieldType%21LinkItem.php/class/LinkItem/11.x),
   [Sanity schema types](https://www.sanity.io/docs/studio/schema-types).
2. **Continue the typed-block work already tracked in Beads.** Use the
   proposed ordered variants for inline content. Payload blocks offer a close
   comparison for JSON shape and editor behaviour. Directus and Drupal also
   show what references to independently managed components would entail.
   Retain the existing homogeneous collection and keep the shared editor
   component dependency recorded for the block task.
3. **Treat managed media and rich text as separate increments.** Build on the
   [media ADR](../adr/0012-media.md) before adding image and file references,
   then support bounded lists where editors need them. The
   [rich-text ADR](../adr/0022-richtext.md) already selects structured
   Tiptap/ProseMirror JSON. Evaluate Markdown as a separate field for
   plain-text authoring. Put embeds behind an explicit provider and rendering
   policy.
4. **Defer features with separate system requirements.** Connect template
   selection to the theme work and slug URLs to routing and uniqueness.
   Require a concrete data use case before adding exact decimal, general
   JSON or geographic fields. Consider labels, help, hiding and read-only
   presentation as field metadata when the underlying stored value is
   unchanged.

For each implemented increment, check schema loading and validation, editor
round-trips, GraphQL writes and reads, and draft, preview and publication.
Record changes to stored values or public contracts in an ADR. The roadmap
and Beads hold implementation sequencing and acceptance criteria.
