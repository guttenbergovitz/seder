import { Editor, Extension } from '@tiptap/core';
import { TextSelection } from '@tiptap/pm/state';
import StarterKit from '@tiptap/starter-kit';
import Link from '@tiptap/extension-link';

// Keep only the attributes the server accepts (ADR 0041).
const ALLOWED = { heading: ['level'], orderedList: ['start'] };

function clean(node) {
  const out = { type: node.type };
  const keep = ALLOWED[node.type];
  if (keep && node.attrs) {
    const attrs = Object.fromEntries(keep.filter(key => node.attrs[key] != null).map(key => [key, node.attrs[key]]));
    if (node.type !== 'orderedList' || (attrs.start ?? 1) !== 1) out.attrs = attrs;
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
  bulletList: editor => editor.chain().focus().toggleBulletList().run(),
  orderedList: editor => editor.chain().focus().toggleOrderedList().run(),
  blockquote: editor => editor.chain().focus().toggleBlockquote().run(),
  undo: editor => editor.chain().focus().undo().run(),
  redo: editor => editor.chain().focus().redo().run(),
};

const editors = new WeakMap();
let nextEditor = 0;

function mount(root) {
  if (editors.has(root) || root.hasAttribute('data-rich-invalid')) return;
  const textarea = root.querySelector('textarea');
  const surface = root.querySelector('[data-rich-surface]');
  const style = root.querySelector('[data-rich-style]');
  const status = root.querySelector('[data-rich-status]');
  const linkBar = root.querySelector('[data-rich-link]');
  const linkInput = root.querySelector('[data-rich-link-input]');
  const buttons = [...root.querySelectorAll('[data-rich-command]')];
  let content = null;
  try { content = textarea.value.trim() ? JSON.parse(textarea.value) : null; } catch { return; }
  const label = root.previousElementSibling;
  const id = `seder-rich-${++nextEditor}`;
  label.id = `${id}-label`;
  surface.id = `${id}-surface`;
  root.setAttribute('aria-labelledby', label.id);
  root.querySelector('[role=toolbar]').setAttribute('aria-controls', surface.id);
  textarea.setAttribute('aria-labelledby', label.id);

  const sync = editor => {
    textarea.value = JSON.stringify(clean(editor.getJSON()));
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
    style.value = level ? String(level) : 'paragraph';
    const words = editor.getText().trim().split(/\s+/).filter(Boolean).length;
    status.textContent = words === 1 ? '1 word' : `${words} words`;
  };

  const editor = new Editor({
    element: surface,
    content,
    extensions: [
      StarterKit.configure({
        code: false, codeBlock: false, horizontalRule: false, strike: false, underline: false,
        link: false, heading: { levels: [2, 3, 4] }, trailingNode: false,
      }),
      MoveBlock,
      SederLink.configure({ openOnClick: false, autolink: false, linkOnPaste: false, isAllowedUri: href => typeof href === 'string' && validHref(href) }),
    ],
    editorProps: {
      attributes: {
        class: 'rich-content', role: 'textbox', 'aria-multiline': 'true',
        'aria-labelledby': root.getAttribute('aria-labelledby'),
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

  style.addEventListener('change', () => {
    const chain = editor.chain().focus();
    if (style.value === 'paragraph') chain.setParagraph().run();
    else chain.setHeading({ level: Number(style.value) }).run();
  });
  for (const button of buttons) {
    // Keep the editor selection when a toolbar button is pressed with the mouse.
    button.addEventListener('mousedown', event => event.preventDefault());
    button.addEventListener('click', () => {
      if (button.dataset.richCommand === 'link') openLink();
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
