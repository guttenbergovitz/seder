import { Editor, Extension, Node as TiptapNode } from '@tiptap/core';
import { TextSelection } from '@tiptap/pm/state';
import StarterKit from '@tiptap/starter-kit';
import Link from '@tiptap/extension-link';
import { Table, TableCell, TableHeader, TableRow } from '@tiptap/extension-table';

// Keep only the attributes the server accepts (ADR 0041).
const ALLOWED = {
  heading: ['level'], orderedList: ['start'], image: ['media', 'alt', 'caption'], table: ['caption'],
  tableCell: ['colspan', 'rowspan'], tableHeader: ['colspan', 'rowspan'],
  record: ['type', 'id'],
  embed: ['provider', 'url', 'id', 'hash', 'title', 'author', 'thumbnail', 'width', 'height', 'text', 'caption'],
};
const SPANS = new Set(['colspan', 'rowspan']);

function clean(node) {
  const out = { type: node.type };
  const keep = ALLOWED[node.type];
  if (keep && node.attrs) {
    const attrs = Object.fromEntries(keep
      .filter(key => node.attrs[key] != null && node.attrs[key] !== '')
      .filter(key => !SPANS.has(key) || node.attrs[key] !== 1)
      .map(key => [key, node.attrs[key]]));
    // Spans of 1, a first number of 1 and an empty caption are the server defaults.
    if (Object.keys(attrs).length && (node.type !== 'orderedList' || (attrs.start ?? 1) !== 1)) out.attrs = attrs;
  }
  if (node.text !== undefined) out.text = node.text;
  if (node.marks?.length) {
    out.marks = node.marks.map(mark => mark.type === 'link'
      ? { type: 'link', attrs: { href: mark.attrs.href } } : { type: mark.type });
  }
  if (node.content) out.content = node.content.map(clean);
  return out;
}

// Mirrors schema::rich_text::link_address.
function validHref(href) {
  if (new TextEncoder().encode(href).length > 2048
      || /[\s\p{White_Space}\p{Cc}\\]/u.test(href)
      || /%(?![\da-f]{2})/i.test(href)) return false;
  if (href.startsWith('#') || (href.startsWith('/') && !href.startsWith('//'))) return true;
  if (!/^https?:\/\/[^/?#]/i.test(href)) return false;
  try {
    const url = new URL(href);
    return (url.protocol === 'http:' || url.protocol === 'https:') && url.hostname !== '';
  } catch {
    return false;
  }
}

const SederLink = Link.extend({
  addAttributes() {
    return { href: { default: null } };
  },
  addKeyboardShortcuts() {
    return { 'Mod-k': () => { this.editor.emit('seder-link'); return true; } };
  },
});

// A block image from the media library (ADR 0051). It stores the media ID
// and per-use alt and caption; the editor shows the authenticated original.
const SederImage = TiptapNode.create({
  name: 'image',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,
  addAttributes() {
    return { media: { default: null }, alt: { default: null }, caption: { default: null } };
  },
  parseHTML() {
    return [{
      tag: 'figure[data-media]',
      getAttrs: element => ({
        media: element.dataset.media,
        alt: element.querySelector('img')?.getAttribute('alt') || null,
        caption: element.querySelector('figcaption')?.textContent || null,
      }),
    }];
  },
  renderHTML({ node }) {
    const image = ['img', {
      src: `/admin/media/${encodeURIComponent(node.attrs.media)}/original`,
      alt: node.attrs.alt ?? '',
    }];
    return node.attrs.caption
      ? ['figure', { 'data-media': node.attrs.media, class: 'rich-figure' }, image, ['figcaption', {}, node.attrs.caption]]
      : ['figure', { 'data-media': node.attrs.media, class: 'rich-figure' }, image];
  },
});

const PROVIDERS = {
  youtube: 'YouTube', vimeo: 'Vimeo', dailymotion: 'Dailymotion', x: 'X', bluesky: 'Bluesky',
  google: 'Google Maps', openstreetmap: 'OpenStreetMap',
};

// A video, post or map (ADR 0056). The value lives in the node's
// attributes; the editor shows a card, never the provider's player.
function embedCard(attrs) {
  const label = attrs.title || attrs.text || attrs.url;
  const meta = [attrs.author, PROVIDERS[attrs.provider]].filter(Boolean).join(' · ');
  const text = ['div', {}, ['strong', {}, label], ['span', {}, meta]];
  const card = attrs.thumbnail ? [['img', { src: attrs.thumbnail, alt: '', loading: 'lazy' }], text] : [text];
  return attrs.caption ? [...card, ['em', {}, attrs.caption]] : card;
}

const EMBED_KEYS = ['provider', 'url', 'id', 'hash', 'title', 'author', 'thumbnail', 'width', 'height', 'text', 'caption'];
const SederEmbed = TiptapNode.create({
  name: 'embed',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,
  addAttributes() {
    return Object.fromEntries(EMBED_KEYS.map(key => [key, { default: null }]));
  },
  parseHTML() {
    return [{ tag: 'div[data-embed]', getAttrs: element => { try { return JSON.parse(element.dataset.embed); } catch { return false; } } }];
  },
  renderHTML({ node }) {
    const attrs = Object.fromEntries(Object.entries(node.attrs).filter(([, value]) => value != null));
    return ['div', { class: 'video-card rich-embed', 'data-embed': JSON.stringify(attrs) }, ...embedCard(attrs)];
  },
});

// Names of the record types and details of the records on this page, by ID.
const cards = { types: {}, records: {} };
for (const script of document.querySelectorAll('[data-record-cards]')) {
  const { types, records } = JSON.parse(script.textContent);
  Object.assign(cards.types, types);
  Object.assign(cards.records, records);
}

const recordNote = (type, record) => [
  cards.types[type] ?? type,
  record ? record.unpublished && 'Not published' : 'Unavailable',
].filter(Boolean).join(' · ');

// A record placed as a card (ADR 0103). It stores the type and ID only; the
// label and thumbnail come from the page or from the search results.
const SederRecord = TiptapNode.create({
  name: 'record',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,
  addOptions() {
    return { types: [] };
  },
  addAttributes() {
    return { type: { default: null }, id: { default: null } };
  },
  parseHTML() {
    return [{
      tag: 'div[data-record-id]',
      getAttrs: ({ dataset }) => this.options.types.includes(dataset.recordType)
        && { type: dataset.recordType, id: dataset.recordId },
    }];
  },
  renderHTML({ node }) {
    const { type, id } = node.attrs;
    const record = cards.records[id];
    const text = ['div', {}, ['strong', {}, record?.label ?? id], ['span', {}, recordNote(type, record)]];
    const card = record?.thumbnail ? [['img', { src: record.thumbnail, alt: '', loading: 'lazy' }], text] : [text];
    return ['div', { class: 'video-card rich-embed', 'data-record-type': type, 'data-record-id': id }, ...card];
  },
});

// Tables follow the prosemirror-tables model (ADR 0053). Cells hold
// paragraphs and images only and may span rows and columns.
const SederTable = Table.extend({
  addAttributes() {
    return {
      caption: {
        default: null,
        rendered: false,
        parseHTML: element => element.querySelector('caption')?.textContent || null,
      },
    };
  },
});
// A `table` field edits a document holding exactly one table.
const TableDocument = TiptapNode.create({ name: 'doc', topNode: true, content: 'table' });

// The starting table of a `table` field, with headers where the field requires them.
function emptyTable({ header, maxRows, maxColumns }) {
  const rows = Math.min(3, maxRows);
  const columns = Math.min(3, maxColumns);
  return {
    type: 'table',
    content: Array.from({ length: rows }, (_, row) => ({
      type: 'tableRow',
      content: Array.from({ length: columns }, (_, column) => ({
        type: ((header === 'row' || header === 'both') && row === 0)
          || ((header === 'column' || header === 'both') && column === 0) ? 'tableHeader' : 'tableCell',
        content: [{ type: 'paragraph' }],
      })),
    })),
  };
}

// A table with no text and no images is no value.
function blankTable(node) {
  return !JSON.stringify(node).match(/"type":"(text|image)"/);
}

// The table holding the selection, with its position.
function currentTable(state) {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth--) {
    if ($from.node(depth).type.name === 'table') return { node: $from.node(depth), pos: $from.before(depth) };
  }
  return null;
}

// Moves the top-level block holding the selection past its neighbour.
function moveBlock(editor, direction, dryRun = false) {
  const { state, view } = editor;
  const { $from, $to, from, to } = state.selection;
  if ($from.depth < 1 || $from.index(0) !== $to.index(0)) return false;
  const index = $from.index(0);
  const target = index + direction;
  if (target < 0 || target >= state.doc.childCount) return false;
  if (dryRun) return true;
  const node = state.doc.child(index);
  const start = $from.before(1);
  const shift = direction * state.doc.child(target).nodeSize;
  const tr = state.tr.delete(start, start + node.nodeSize).insert(start + shift, node);
  tr.setSelection(TextSelection.between(tr.doc.resolve(from + shift), tr.doc.resolve(to + shift)));
  view.dispatch(tr.scrollIntoView());
  return true;
}

const MoveBlock = Extension.create({
  name: 'sederMoveBlock',
  addKeyboardShortcuts() {
    return {
      'Alt-ArrowUp': () => moveBlock(this.editor, -1),
      'Alt-ArrowDown': () => moveBlock(this.editor, 1),
    };
  },
});

const COMMANDS = {
  moveUp: editor => { moveBlock(editor, -1); editor.commands.focus(); },
  moveDown: editor => { moveBlock(editor, 1); editor.commands.focus(); },
  bold: editor => editor.chain().focus().toggleBold().run(),
  italic: editor => editor.chain().focus().toggleItalic().run(),
  table: editor => editor.chain().focus().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run(),
  bulletList: editor => editor.chain().focus().toggleBulletList().run(),
  orderedList: editor => editor.chain().focus().toggleOrderedList().run(),
  blockquote: editor => editor.chain().focus().toggleBlockquote().run(),
  undo: editor => editor.chain().focus().undo().run(),
  redo: editor => editor.chain().focus().redo().run(),
};

// Connects the record panel and returns the function that opens it.
function recordPanel(bar, editor) {
  const part = name => bar.querySelector(`[data-rich-record-${name}]`);
  const [type, search, results, apply, remove] = ['type', 'search', 'results', 'apply', 'remove'].map(part);
  for (const option of type.options) option.textContent = cards.types[option.value] ?? option.value;
  let chosen = null;
  let request = 0;
  const choose = id => {
    chosen = id;
    apply.disabled = !id;
    for (const button of results.querySelectorAll('button')) {
      button.setAttribute('aria-pressed', String(button.dataset.id === id));
    }
  };
  const note = text => results.replaceChildren(Object.assign(document.createElement('p'), { className: 'field-note', textContent: text }));
  const find = async () => {
    const current = ++request;
    choose(null);
    let options = null;
    try {
      const response = await fetch(`/admin/${encodeURIComponent(type.value)}/options?q=${encodeURIComponent(search.value)}`,
        { headers: { Accept: 'application/json' } });
      if (response.ok) options = await response.json();
    } catch {}
    if (current !== request) return;
    if (!options) { note('These records could not be loaded.'); return; }
    if (!options.length) { note('No matching records.'); return; }
    results.replaceChildren(...options.map(option => {
      cards.records[option.id] = option;
      const button = Object.assign(document.createElement('button'), { type: 'button', className: 'rich-record__option' });
      button.dataset.id = option.id;
      if (option.thumbnail) {
        button.append(Object.assign(document.createElement('img'), { src: option.thumbnail, alt: '', loading: 'lazy' }));
      }
      button.append(Object.assign(document.createElement('span'), { textContent: option.label }));
      if (option.unpublished) {
        button.append(Object.assign(document.createElement('small'), { textContent: 'Not published' }));
      }
      button.addEventListener('click', () => choose(option.id));
      return button;
    }));
    choose(editor.isActive('record') ? editor.getAttributes('record').id : null);
  };
  const close = () => { bar.hidden = true; editor.commands.focus(); };
  let timer;
  search.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(find, 150); });
  type.addEventListener('change', find);
  apply.addEventListener('click', () => {
    if (!chosen) return;
    const attrs = { type: type.value, id: chosen };
    const chain = editor.chain().focus();
    if (editor.isActive('record')) chain.updateAttributes('record', attrs).run();
    else chain.insertContent({ type: 'record', attrs }).run();
    bar.hidden = true;
  });
  remove.addEventListener('click', () => {
    editor.chain().focus().deleteSelection().run();
    bar.hidden = true;
  });
  part('cancel').addEventListener('click', close);
  bar.addEventListener('keydown', event => {
    if (event.key === 'Escape') { event.preventDefault(); close(); }
    else if (event.key === 'Enter' && event.target === search) event.preventDefault();
  });
  return () => {
    const editing = editor.isActive('record');
    const current = editor.getAttributes('record').type;
    if (editing && [...type.options].some(option => option.value === current)) type.value = current;
    search.value = '';
    remove.hidden = !editing;
    apply.textContent = editing ? 'Replace record' : 'Insert record';
    bar.hidden = false;
    find();
    search.focus();
  };
}

const editors = new WeakMap();
let nextEditor = 0;

function mount(root) {
  if (editors.has(root) || root.hasAttribute('data-rich-invalid')) return;
  const textarea = root.querySelector('textarea');
  const surface = root.querySelector('[data-rich-surface]');
  const style = root.querySelector('[data-rich-style]');
  const field = root.hasAttribute('data-table-field') ? {
    header: root.dataset.tableHeader,
    maxRows: Number(root.dataset.tableRows),
    maxColumns: Number(root.dataset.tableColumns),
    links: root.hasAttribute('data-table-links'),
    images: root.hasAttribute('data-table-images'),
    caption: root.hasAttribute('data-table-caption'),
  } : null;
  const recordTypes = root.dataset.richRecords?.split(',') ?? [];
  const status = root.querySelector('[data-rich-status]');
  const linkBar = root.querySelector('[data-rich-link]');
  const linkInput = root.querySelector('[data-rich-link-input]');
  const buttons = [...root.querySelectorAll('[data-rich-command]')];
  let content = null;
  try { content = textarea.value.trim() ? JSON.parse(textarea.value) : null; } catch { return; }
  if (field) content = { type: 'doc', content: [content ?? emptyTable(field)] };
  const label = root.previousElementSibling;
  const id = `seder-rich-${++nextEditor}`;
  label.id = `${id}-label`;
  surface.id = `${id}-surface`;
  root.setAttribute('aria-labelledby', label.id);
  root.querySelector('[role=toolbar]').setAttribute('aria-controls', surface.id);
  textarea.setAttribute('aria-labelledby', label.id);

  const sync = editor => {
    const doc = clean(editor.getJSON());
    if (!field) textarea.value = JSON.stringify(doc);
    else textarea.value = blankTable(doc.content[0]) ? '' : JSON.stringify(doc.content[0]);
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  };
  const refresh = editor => {
    for (const button of buttons) {
      const command = button.dataset.richCommand;
      if (command === 'undo' || command === 'redo') button.disabled = !editor.can()[command]();
      else if (command === 'moveUp' || command === 'moveDown') button.disabled = !moveBlock(editor, command === 'moveUp' ? -1 : 1, true);
      else button.setAttribute('aria-pressed', String(editor.isActive(command)));
    }
    const level = [2, 3, 4].find(level => editor.isActive('heading', { level }));
    if (style) style.value = level ? String(level) : 'paragraph';
    refreshTable(editor);
    const words = editor.getText().trim().split(/\s+/).filter(Boolean).length;
    status.textContent = words === 1 ? '1 word' : `${words} words`;
  };

  // Table bar: shown while the selection is inside a table.
  const tableBar = root.querySelector('[data-rich-table]');
  const tableCaption = tableBar.querySelector('[data-rich-table-caption]');
  const tableButtons = [...tableBar.querySelectorAll('[data-rich-table-command]')];
  const refreshTable = editor => {
    const table = currentTable(editor.state);
    tableBar.hidden = !table;
    if (!table) return;
    if (document.activeElement !== tableCaption) tableCaption.value = table.node.attrs.caption ?? '';
    const rows = table.node.childCount;
    const columns = table.node.firstChild.childCount;
    const firstRow = table.node.firstChild;
    const headerRow = firstRow.childCount > 0 && [...firstRow.children].every(cell => cell.type.name === 'tableHeader');
    const headerColumn = [...table.node.children].every(row => row.firstChild?.type.name === 'tableHeader');
    for (const button of tableButtons) {
      const command = button.dataset.richTableCommand;
      if (command === 'toggleHeaderRow') button.setAttribute('aria-pressed', String(headerRow));
      else if (command === 'toggleHeaderColumn') button.setAttribute('aria-pressed', String(headerColumn));
      else button.disabled = !editor.can()[command]()
        || (field && command === 'addRowAfter' && rows >= field.maxRows)
        || (field && command === 'addColumnAfter' && columns >= field.maxColumns)
        || (field && command === 'deleteRow' && rows <= 1)
        || (field && command === 'deleteColumn' && columns <= 1);
    }
  };

  if (field) {
    // The field fixes headers and keeps its single table.
    for (const button of tableButtons) {
      if (['toggleHeaderRow', 'toggleHeaderColumn', 'deleteTable'].includes(button.dataset.richTableCommand)) button.remove();
    }
    tableButtons.splice(0, tableButtons.length, ...tableBar.querySelectorAll('[data-rich-table-command]'));
    if (!field.caption) tableCaption.remove();
  }
  const cellContent = !field || field.images ? '(paragraph | image)+' : 'paragraph+';

  const editor = new Editor({
    element: surface,
    content,
    extensions: [
      StarterKit.configure({
        document: !field,
        code: false, codeBlock: false, horizontalRule: false, strike: false, underline: false,
        link: false, heading: { levels: [2, 3, 4] }, trailingNode: false,
      }),
      ...field ? [TableDocument] : [MoveBlock],
      ...!field || field.images ? [SederImage] : [],
      ...field ? [] : [SederEmbed, SederRecord.configure({ types: recordTypes })],
      SederTable.configure({ resizable: false, allowTableNodeSelection: false }),
      TableRow,
      TableHeader.extend({ content: cellContent }),
      TableCell.extend({ content: cellContent }),
      ...!field || field.links ? [SederLink.configure({ openOnClick: false, autolink: false, linkOnPaste: false, isAllowedUri: href => typeof href === 'string' && validHref(href) })] : [],
    ],
    editorProps: {
      attributes: {
        class: 'rich-content', role: 'textbox', 'aria-multiline': 'true',
        'aria-labelledby': root.getAttribute('aria-labelledby'),
        ...Object.fromEntries(['aria-describedby', 'aria-invalid']
          .filter(attribute => textarea.hasAttribute(attribute))
          .map(attribute => [attribute, textarea.getAttribute(attribute)])),
      },
    },
    onUpdate: ({ editor }) => sync(editor),
    onTransaction: ({ editor }) => refresh(editor),
    onCreate: ({ editor }) => refresh(editor),
  });

  const openLink = () => {
    linkInput.value = editor.getAttributes('link').href ?? '';
    linkInput.removeAttribute('aria-invalid');
    linkBar.hidden = false;
    linkInput.focus();
    linkInput.select();
  };
  const closeLink = () => {
    linkBar.hidden = true;
    editor.commands.focus();
  };
  const applyLink = () => {
    const href = linkInput.value.trim();
    if (href === '') {
      editor.chain().focus().extendMarkRange('link').unsetLink().run();
    } else if (!validHref(href)) {
      linkInput.setAttribute('aria-invalid', 'true');
      return;
    } else {
      editor.chain().focus().extendMarkRange('link').setLink({ href }).run();
    }
    linkBar.hidden = true;
  };
  // Image panel: choose a library image and set this use's alt and caption.
  const imageBar = root.querySelector('[data-rich-image]');
  const imageSearch = imageBar.querySelector('[data-rich-image-search]');
  const imageResults = imageBar.querySelector('[data-rich-image-results]');
  const imageAlt = imageBar.querySelector('[data-rich-image-alt]');
  const imageCaption = imageBar.querySelector('[data-rich-image-caption]');
  const imageApply = imageBar.querySelector('[data-rich-image-apply]');
  const imageRemove = imageBar.querySelector('[data-rich-image-remove]');
  let chosenMedia = null;
  let imageRequest = 0;
  const choose = id => {
    chosenMedia = id;
    imageApply.disabled = !id;
    imageResults.querySelectorAll('button').forEach(button => {
      button.setAttribute('aria-pressed', String(button.dataset.media === id));
    });
  };
  const searchImages = async () => {
    const current = ++imageRequest;
    let options = [];
    try {
      const response = await fetch(`/admin/media:image/options?q=${encodeURIComponent(imageSearch.value)}`,
        { headers: { Accept: 'application/json' } });
      if (response.ok) options = await response.json();
    } catch {}
    if (current !== imageRequest) return;
    imageResults.replaceChildren(...options.map(option => {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'rich-image__option';
      button.dataset.media = option.id;
      button.setAttribute('aria-label', option.label);
      button.title = option.label;
      const thumb = document.createElement('img');
      thumb.src = option.thumbnail;
      thumb.alt = '';
      thumb.loading = 'lazy';
      button.append(thumb);
      button.addEventListener('click', () => choose(option.id));
      return button;
    }));
    if (!options.length) {
      const empty = document.createElement('p');
      empty.className = 'field-note';
      empty.textContent = 'No matching images. Upload images in the media library.';
      imageResults.append(empty);
    }
    choose(chosenMedia);
  };
  const imageUpload = imageBar.querySelector('[data-rich-image-upload]');
  imageUpload?.addEventListener('click', () => {
    document.dispatchEvent(new CustomEvent('seder:open-media-drawer', {
      detail: {
        type: 'media:image',
        onSelect: async option => {
          chosenMedia = option.id;
          await searchImages();
          choose(option.id);
        },
      },
    }));
  });
  let imageTimer;
  imageSearch.addEventListener('input', () => {
    clearTimeout(imageTimer);
    imageTimer = setTimeout(searchImages, 150);
  });
  const openImage = () => {
    const editing = editor.isActive('image');
    const attrs = editing ? editor.getAttributes('image') : {};
    imageAlt.value = attrs.alt ?? '';
    imageCaption.value = attrs.caption ?? '';
    imageSearch.value = '';
    imageRemove.hidden = !editing;
    imageApply.textContent = editing ? 'Update image' : 'Insert image';
    chosenMedia = attrs.media ?? null;
    imageBar.hidden = false;
    searchImages();
    imageSearch.focus();
  };
  const closeImage = () => {
    imageBar.hidden = true;
    editor.commands.focus();
  };
  imageApply.addEventListener('click', () => {
    if (!chosenMedia) return;
    const attrs = {
      media: chosenMedia,
      alt: imageAlt.value.trim() || null,
      caption: imageCaption.value.trim() || null,
    };
    const chain = editor.chain().focus();
    if (editor.isActive('image')) chain.updateAttributes('image', attrs).run();
    else chain.insertContent({ type: 'image', attrs }).run();
    imageBar.hidden = true;
  });
  imageRemove.addEventListener('click', () => {
    editor.chain().focus().deleteSelection().run();
    imageBar.hidden = true;
  });
  imageBar.querySelector('[data-rich-image-cancel]').addEventListener('click', closeImage);
  imageBar.addEventListener('keydown', event => {
    if (event.key === 'Escape') { event.preventDefault(); closeImage(); }
  });

  for (const button of tableButtons) {
    button.addEventListener('mousedown', event => event.preventDefault());
    button.addEventListener('click', () => editor.chain().focus()[button.dataset.richTableCommand]().run());
  }
  tableCaption.addEventListener('input', () => {
    const table = currentTable(editor.state);
    if (!table) return;
    const caption = tableCaption.value.trim() || null;
    editor.view.dispatch(editor.state.tr.setNodeAttribute(table.pos, 'caption', caption));
  });
  tableCaption.addEventListener('keydown', event => {
    if (event.key === 'Enter' || event.key === 'Escape') { event.preventDefault(); editor.commands.focus(); }
  });

  // Embed panel: paste a link, check the preview, add a caption.
  const embedBar = root.querySelector('[data-rich-embed]');
  const embedUrl = embedBar.querySelector('[data-rich-embed-url]');
  const embedStatus = embedBar.querySelector('[data-rich-embed-status]');
  const embedPreview = embedBar.querySelector('[data-rich-embed-preview]');
  const embedCaption = embedBar.querySelector('[data-rich-embed-caption]');
  const embedApply = embedBar.querySelector('[data-rich-embed-apply]');
  const embedRemove = embedBar.querySelector('[data-rich-embed-remove]');
  let embedValue = null;
  let embedRequest = 0;
  const showEmbed = () => {
    embedApply.disabled = !embedValue;
    embedPreview.hidden = !embedValue;
    embedPreview.replaceChildren();
    if (!embedValue) return;
    for (const [tag, attrs, ...children] of embedCard(embedValue)) {
      const element = Object.assign(document.createElement(tag), tag === 'img' ? attrs : {});
      if (tag === 'div') {
        for (const [child, , text] of children) element.append(Object.assign(document.createElement(child), { textContent: text }));
      } else if (tag !== 'img') element.textContent = children[0];
      embedPreview.append(element);
    }
  };
  const lookUpEmbed = async () => {
    const current = ++embedRequest;
    const link = embedUrl.value.trim();
    if (!link) { embedValue = null; embedStatus.textContent = ''; showEmbed(); return; }
    if (embedValue && embedValue.url === link) return;
    embedStatus.textContent = 'Looking up the link…';
    let reply = null;
    let ok = false;
    try {
      const response = await fetch(`/admin/embed-lookup?url=${encodeURIComponent(link)}`, { headers: { Accept: 'application/json' } });
      ok = response.ok;
      reply = await response.json();
    } catch {}
    if (current !== embedRequest) return;
    embedValue = ok ? reply : reply?.value ?? null;
    embedStatus.textContent = ok ? '' : reply?.error ?? 'The link could not be looked up.';
    showEmbed();
  };
  let embedTimer;
  embedUrl.addEventListener('input', () => { clearTimeout(embedTimer); embedTimer = setTimeout(lookUpEmbed, 400); });
  embedUrl.addEventListener('change', () => { clearTimeout(embedTimer); lookUpEmbed(); });
  const openEmbed = () => {
    const editing = editor.isActive('embed');
    const attrs = editing ? editor.getAttributes('embed') : {};
    embedValue = editing ? Object.fromEntries(Object.entries(attrs).filter(([, value]) => value != null)) : null;
    embedUrl.value = embedValue?.url ?? '';
    embedCaption.value = embedValue?.caption ?? '';
    embedStatus.textContent = '';
    embedRemove.hidden = !editing;
    embedApply.textContent = editing ? 'Update embed' : 'Insert embed';
    showEmbed();
    embedBar.hidden = false;
    embedUrl.focus();
  };
  const closeEmbed = () => { embedBar.hidden = true; editor.commands.focus(); };
  embedApply.addEventListener('click', () => {
    if (!embedValue) return;
    const caption = embedCaption.value.trim();
    const attrs = Object.fromEntries(EMBED_KEYS.map(key => [key, embedValue[key] ?? null]));
    attrs.caption = caption || null;
    const chain = editor.chain().focus();
    if (editor.isActive('embed')) chain.updateAttributes('embed', attrs).run();
    else chain.insertContent({ type: 'embed', attrs }).run();
    embedBar.hidden = true;
  });
  embedRemove.addEventListener('click', () => {
    editor.chain().focus().deleteSelection().run();
    embedBar.hidden = true;
  });
  embedBar.querySelector('[data-rich-embed-cancel]').addEventListener('click', closeEmbed);
  embedBar.addEventListener('keydown', event => {
    if (event.key === 'Escape') { event.preventDefault(); closeEmbed(); }
  });

  // Record panel: find a record of an allowed type and place it as a card.
  const recordBar = root.querySelector('[data-rich-record]');
  const openRecord = recordBar && recordPanel(recordBar, editor);

  editor.on('seder-link', openLink);
  root.querySelector('[data-rich-link-apply]').addEventListener('click', applyLink);
  root.querySelector('[data-rich-link-remove]').addEventListener('click', () => {
    editor.chain().focus().extendMarkRange('link').unsetLink().run();
    linkBar.hidden = true;
  });
  linkInput.addEventListener('keydown', event => {
    if (event.key === 'Enter') { event.preventDefault(); applyLink(); }
    else if (event.key === 'Escape') { event.preventDefault(); closeLink(); }
  });

  style?.addEventListener('change', () => {
    const chain = editor.chain().focus();
    if (style.value === 'paragraph') chain.setParagraph().run();
    else chain.setHeading({ level: Number(style.value) }).run();
  });
  for (const button of buttons) {
    // Keep the editor selection when a toolbar button is pressed with the mouse.
    button.addEventListener('mousedown', event => event.preventDefault());
    button.addEventListener('click', () => {
      if (button.dataset.richCommand === 'link') openLink();
      else if (button.dataset.richCommand === 'image') openImage();
      else if (button.dataset.richCommand === 'embed') openEmbed();
      else if (button.dataset.richCommand === 'record') openRecord();
      else COMMANDS[button.dataset.richCommand](editor);
    });
  }
  surface.addEventListener('click', event => {
    if (event.target === surface) editor.commands.focus('end');
  });
  textarea.hidden = true;
  root.dataset.ready = '';
  editors.set(root, editor);
}

const selector = '[data-rich-editor]';
document.querySelectorAll(selector).forEach(mount);
new MutationObserver(records => {
  const removed = new Set();
  for (const record of records) {
    for (const node of record.addedNodes) {
      if (node.nodeType !== Node.ELEMENT_NODE || !node.isConnected) continue;
      if (node.matches(selector)) mount(node);
      node.querySelectorAll(selector).forEach(mount);
    }
    for (const node of record.removedNodes) {
      if (node.nodeType !== Node.ELEMENT_NODE || node.isConnected) continue;
      if (node.matches(selector)) removed.add(node);
      node.querySelectorAll(selector).forEach(root => removed.add(root));
    }
  }
  for (const root of removed) editors.get(root)?.destroy();
}).observe(document.body, { childList: true, subtree: true });
