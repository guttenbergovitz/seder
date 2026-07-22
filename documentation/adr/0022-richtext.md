# 22. Richtext field type

- Status: accepted
- Date: 2026-07-22

## Context

Content fields need rich text editing: headings, lists, bold, italic, links,
embedded images, custom blocks (callouts, code blocks). Three approaches exist:

1. **HTML blob** — store raw HTML, sanitize on output
2. **Markdown** — parse to HTML on render
3. **Structured JSON** — store editor state as typed blocks

HTML is not queryable (cannot extract headings, search within blocks). Markdown
lacks expressiveness for custom blocks. Both are strings, not validated
structures.

Structured JSON (Portable Text, Tiptap/ProseMirror, Draft.js, Slate) treats
richtext as typed documents: paragraphs, headings, images are first-class
objects with validation.

## Decision

Richtext fields store **Tiptap/ProseMirror JSON format**: a typed document tree
with nodes (blocks), marks (inline formatting), and attributes. The admin panel
uses Tiptap editor (vanilla JS, built on ProseMirror). Custom blocks are
supported via Tiptap extensions.

Media files embedded as UUID references (not URLs), resolved at query time.
Images and custom blocks are draggable for reordering.

## Rationale

### Why structured JSON?

- **Queryable:** Extract headings, search within paragraphs, filter by block type
- **Validated:** Schema enforces allowed blocks and marks per content type
- **Extensible:** Custom blocks (callout, code, embed) without HTML hacks
- **Type-safe:** Deserializes to Rust enums with compile-time validation

### Why Tiptap JSON over Portable Text?

Portable Text (Sanity convention) simpler syntax but requires transform layer
from Tiptap output. Tiptap JSON native to editor:

- No transform step (ponytail: less code)
- Richer attribute system (custom block props easier)
- ProseMirror ecosystem compatibility
- 30% storage overhead vs Portable Text acceptable (PostgreSQL JSONB compresses)

### Why Tiptap editor?

- Vanilla JS (works with Alpine.js, no React/SPA per ADR 0002)
- Outputs ProseMirror JSON natively
- Extensible (custom nodes/marks via extensions)
- Drag-drop reordering built-in
- Battle-tested (ProseMirror foundation)

Alternatives:
- **Slate** — requires React (conflict ADR 0002)
- **Editor.js** — simpler but less flexible
- **ProseMirror raw** — too low-level, Tiptap is clean wrapper

### Why UUID references for media?

Embedding URLs (`/media/photo.jpg`) breaks if file renamed or moved. UUID
references (`"asset": "01932e4f-..."`) resolve at query time:

- Media metadata (alt, focal point) lives in media record, not duplicated
- Derivative URLs generated on-demand (presets per ADR 0012)
- References validated (foreign key to `records` where `type = 'media'`)

## Implementation

### Schema definition

```yaml
article:
  fields:
    body:
      type: richtext
      blocks:  # allowed block types
        - paragraph
        - heading
        - bulletList
        - orderedList
        - image
        - codeBlock
        - callout:
            variant: [info, warning, error]
            title: text
      marks:  # allowed inline marks
        - bold
        - italic
        - code
        - link
```

Omitting `blocks` allows all standard blocks. Omitting `marks` allows all
standard marks.

### Storage format (Tiptap JSON)

Stored in `records.data` as JSON:

```json
{
  "title": "Article Title",
  "body": {
    "type": "doc",
    "content": [
      {
        "type": "heading",
        "attrs": {"level": 2},
        "content": [{"type": "text", "text": "Section"}]
      },
      {
        "type": "paragraph",
        "content": [
          {"type": "text", "text": "Bold text", "marks": [{"type": "bold"}]}
        ]
      },
      {
        "type": "image",
        "attrs": {
          "asset": "01932e4f-c9ab-7a8c-9c43-227f164d41e3",
          "alt": "Image description",
          "caption": "Optional caption"
        }
      },
      {
        "type": "callout",
        "attrs": {
          "variant": "warning",
          "title": "Important"
        },
        "content": [
          {
            "type": "paragraph",
            "content": [{"type": "text", "text": "Callout content"}]
          }
        ]
      }
    ]
  }
}
```

Root node: always `{"type": "doc", "content": [...]}`.

### Standard block types

| Block | Attrs | Content |
|-------|-------|---------|
| `paragraph` | — | inline |
| `heading` | `level` (1-6) | inline |
| `bulletList` | — | `listItem` nodes |
| `orderedList` | — | `listItem` nodes |
| `listItem` | — | block (usually `paragraph`) |
| `codeBlock` | `language` | text |
| `blockquote` | — | block |
| `image` | `asset` (UUID), `alt`, `caption` | — |
| `horizontalRule` | — | — |

### Standard marks (inline formatting)

| Mark | Attrs |
|------|-------|
| `bold` | — |
| `italic` | — |
| `code` | — |
| `strike` | — |
| `link` | `href`, `target` |
| `underline` | — |

### Custom blocks

Defined as Tiptap extensions, registered in admin editor:

```js
// Custom callout block extension
const Callout = Node.create({
  name: 'callout',
  group: 'block',
  content: 'block+',  // nested content (paragraphs, lists, etc.)
  draggable: true,    // draggable in editor

  addAttributes() {
    return {
      variant: {
        default: 'info',
        parseHTML: el => el.getAttribute('data-variant'),
        renderHTML: attrs => ({ 'data-variant': attrs.variant })
      },
      title: { default: '' }
    }
  },

  parseHTML() {
    return [{ tag: 'div[data-type="callout"]' }]
  },

  renderHTML({ node, HTMLAttributes }) {
    return [
      'div',
      mergeAttributes(HTMLAttributes, { 'data-type': 'callout' }),
      ['div', { class: 'callout-title' }, node.attrs.title],
      ['div', { class: 'callout-content' }, 0]  // 0 = content slot
    ]
  }
})
```

Output JSON:
```json
{
  "type": "callout",
  "attrs": {
    "variant": "warning",
    "title": "Note"
  },
  "content": [
    {"type": "paragraph", "content": [...]}
  ]
}
```

Draggable: Tiptap handles drag-drop natively when `draggable: true`.

### Media embedding

Images stored as UUID references:

```json
{
  "type": "image",
  "attrs": {
    "asset": "01932e4f-c9ab-7a8c-9c43-227f164d41e3",
    "alt": "Description",
    "caption": "Photo from event"
  }
}
```

**Upload flow:**
1. User clicks "Add image" in Tiptap toolbar
2. File picker opens (media library or upload)
3. Upload → `POST /media` → returns `{"id": "uuid"}`
4. Insert image node with `asset: uuid`
5. Save article → richtext contains reference

**Draggable:** Images are `draggable: true` by default in Tiptap. User drags
to reorder.

**GraphQL resolution:**
```graphql
query {
  article(id: "...") {
    body {
      ... on ImageBlock {
        asset {
          id
          url
          alt
          focalPoint { x y }
          preset(name: "large") { url width height }
        }
        caption
      }
      ... on ParagraphBlock {
        content { text marks }
      }
    }
  }
}
```

Backend resolves `asset` UUID → fetches media record → returns URL, metadata.

### Validation (Rust)

```rust
#[derive(Deserialize)]
struct RichtextDocument {
    r#type: DocumentType,  // must be "doc"
    content: Vec<Block>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum DocumentType {
    Doc,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Block {
    Paragraph {
        #[serde(default)]
        content: Vec<Inline>,
    },
    Heading {
        attrs: HeadingAttrs,
        content: Vec<Inline>,
    },
    Image {
        attrs: ImageAttrs,
    },
    Callout {
        attrs: CalloutAttrs,
        content: Vec<Block>,
    },
    CodeBlock {
        attrs: CodeBlockAttrs,
        content: Vec<Inline>,
    },
    BulletList {
        content: Vec<ListItem>,
    },
    // ...
}

#[derive(Deserialize)]
struct ImageAttrs {
    asset: Uuid,  // validated: exists in records where type='media'
    alt: Option<String>,
    caption: Option<String>,
}

#[derive(Deserialize)]
struct CalloutAttrs {
    variant: CalloutVariant,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CalloutVariant {
    Info,
    Warning,
    Error,
}
```

Validation steps:
1. Deserialize JSON to typed structs (fails if invalid structure)
2. Check allowed blocks/marks against schema definition
3. Validate media UUIDs exist (foreign key check)
4. Validate custom block attrs (variant enums, required fields)

### Admin panel integration

```html
<!-- askama template -->
<div x-data="richtextEditor" x-init="init()">
  <div id="editor"></div>
  <input type="hidden" name="body" :value="JSON.stringify(content)">
</div>

<script>
Alpine.data('richtextEditor', () => ({
  editor: null,
  content: {{ initial_content | json }},  // server-rendered initial state

  init() {
    this.editor = new Editor({
      element: document.querySelector('#editor'),
      extensions: [
        Document,
        Paragraph,
        Text,
        Heading,
        Bold,
        Italic,
        Link,
        BulletList,
        OrderedList,
        ListItem,
        CodeBlock,
        Image.configure({ draggable: true }),
        Callout.configure({ draggable: true }),
        // ... custom extensions
      ],
      content: this.content,
      onUpdate: ({ editor }) => {
        this.content = editor.getJSON()
      }
    })
  }
}))
</script>
```

Drag-drop: enabled via Tiptap's `draggable: true` on node extensions. No
additional code required.

### HTML rendering

Server-side serializer (Rust):

```rust
fn render_block(block: &Block) -> String {
    match block {
        Block::Heading { attrs, content } => {
            format!("<h{}>{}</h{}>", attrs.level, render_inline(content), attrs.level)
        }
        Block::Paragraph { content } => {
            format!("<p>{}</p>", render_inline(content))
        }
        Block::Image { attrs } => {
            let media = fetch_media(attrs.asset);  // resolve UUID
            format!(
                "<figure><img src=\"{}\" alt=\"{}\"><figcaption>{}</figcaption></figure>",
                media.preset_url("large"),
                attrs.alt.as_deref().unwrap_or(&media.alt),
                attrs.caption.as_deref().unwrap_or("")
            )
        }
        Block::Callout { attrs, content } => {
            format!(
                "<div class=\"callout callout-{}\" data-title=\"{}\">{}</div>",
                attrs.variant.to_string(),
                attrs.title,
                content.iter().map(render_block).collect::<String>()
            )
        }
        // ...
    }
}
```

Or: expose structured data via GraphQL, let client render.

## Consequences

- Richtext stored as JSON (1-3KB typical article body). JSONB compression
  reduces overhead.
- Schema changes (add/remove allowed blocks) require content migration if
  removing blocks that exist in content.
- Custom blocks defined in three places: schema YAML (validation), Tiptap
  extension (editor), Rust enum (backend). Keep in sync.
- Media references validated on write. Deleting media record with active
  references requires handling (cascade delete, orphan check, or reference
  count).
- Drag-drop reordering works for all blocks and images without extra code
  (Tiptap built-in).
- HTML rendering optional (can serve JSON via GraphQL and let client render).
- Search: full-text index on richtext field extracts text from all blocks,
  strips marks (per ADR 0019).

## Non-goals (v1)

- Collaborative editing (operational transforms, CRDT)
- Version history within richtext field (use record revisions per ADR 0009)
- Inline comments/annotations
- Real-time preview (server-side render on save only)
- Markdown input mode (Tiptap supports it via extension, deferred)
