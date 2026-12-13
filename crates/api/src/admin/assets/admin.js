const root = document.documentElement;
const systemTheme = matchMedia('(prefers-color-scheme: dark)');

function savedTheme() {
  try {
    return localStorage.getItem(root.dataset.themeKey);
  } catch {
    return null;
  }
}

function saveTheme(theme) {
  try {
    localStorage.setItem(root.dataset.themeKey, theme);
  } catch {}
}

systemTheme.addEventListener('change', event => {
  if (!savedTheme()) root.dataset.theme = event.matches ? 'dark' : 'light';
});

document.addEventListener('click', event => {
  const toggle = event.target.closest('[data-theme-toggle]');
  if (!toggle) return;
  const theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
  root.dataset.theme = theme;
  saveTheme(theme);
});

function renameOrderedInputs(scope, from, to) {
  const rename = value => value.startsWith(from) ? to + value.slice(from.length) : value;
  scope.querySelectorAll('[name]').forEach(input => {
    input.name = rename(input.name);
  });
  scope.querySelectorAll('[data-field-name]').forEach(group => {
    group.dataset.fieldName = rename(group.dataset.fieldName);
  });
  scope.querySelectorAll('template').forEach(template => {
    renameOrderedInputs(template.content, from, to);
  });
}

document.addEventListener('click', event => {
  const button = event.target.closest('button[data-collection-action]');
  if (!button) return;
  const group = button.closest('[data-collection]');
  const items = group.querySelector(':scope > [data-collection-items]');
  const action = button.dataset.collectionAction;
  const add = group.querySelector(':scope > [data-collection-action="add"]');
  const limit = group.dataset.limit === undefined ? Infinity : Number(group.dataset.limit);
  const relationState = group.querySelector(':scope > [data-relation-state]');
  let nextFocus = button;
  if (action === 'add' && items.children.length < limit) {
    const picker = group.querySelector(':scope > label > [data-block-picker]');
    const template = picker
      ? Array.from(group.querySelectorAll(':scope > template[data-block-template]'))
        .find(template => template.dataset.blockTemplate === picker.value)
      : group.querySelector(':scope > template');
    if (!template) return;
    const index = group.dataset.nextIndex++;
    const fragment = template.content.cloneNode(true);
    fragment.querySelector('[data-collection-item]').dataset.collectionIndex = index;
    const prefix = group.dataset.fieldName;
    renameOrderedInputs(fragment, `${prefix}.__INDEX__.`, `${prefix}.${index}.`);
    const firstField = fragment.querySelector('input:not([type="hidden"]), textarea, select');
    items.append(fragment);
    nextFocus = firstField ?? items.lastElementChild.querySelector('button');
  } else if (action === 'remove') {
    const row = button.closest('[data-collection-item]');
    const neighbour = row.nextElementSibling ?? row.previousElementSibling;
    nextFocus = neighbour?.querySelector('[data-collection-action="remove"]') ?? add;
    row.remove();
  } else if (action === 'up') {
    const row = button.closest('[data-collection-item]');
    if (row.previousElementSibling) items.insertBefore(row, row.previousElementSibling);
  } else if (action === 'down') {
    const row = button.closest('[data-collection-item]');
    if (row.nextElementSibling) items.insertBefore(row.nextElementSibling, row);
  }
  if (relationState && (action === 'add' || action === 'remove')) relationState.value = 'array';
  add.disabled = items.children.length >= limit;
  Array.from(items.children).forEach((row, index) => {
    row.querySelector('[data-collection-label]').textContent = `Item ${index + 1}`;
  });
  nextFocus?.focus();
});

document.querySelectorAll('form').forEach(form => form.addEventListener('submit', () => {
  // Renumber children while their names still contain the original parent prefix.
  Array.from(form.querySelectorAll('[data-collection]')).reverse().forEach(group => {
    const prefix = group.dataset.fieldName;
    group.querySelectorAll(':scope > [data-collection-items] > [data-collection-item]').forEach((row, index) => {
      const oldIndex = row.dataset.collectionIndex;
      renameOrderedInputs(row, `${prefix}.${oldIndex}.`, `${prefix}.${index}.`);
      row.dataset.collectionIndex = index;
    });
  });
}));

const referenceLabels = JSON.parse(document.querySelector('[data-reference-labels]')?.textContent || '{}');
let referenceCount = 0;

// Turns an ID input into a combobox that searches records by label (ADR 0042).
function enhanceReference(picker) {
  if (picker.dataset.ready !== undefined) return;
  picker.dataset.ready = '';
  const value = picker.querySelector('[data-reference-value]');
  const listId = `reference-options-${++referenceCount}`;
  const search = document.createElement('input');
  search.type = 'text';
  search.className = 'reference-search';
  search.autocomplete = 'off';
  search.placeholder = 'Search by name or title';
  search.setAttribute('role', 'combobox');
  search.setAttribute('aria-autocomplete', 'list');
  search.setAttribute('aria-expanded', 'false');
  search.setAttribute('aria-controls', listId);
  const list = document.createElement('ul');
  list.id = listId;
  list.className = 'reference-options';
  list.setAttribute('role', 'listbox');
  list.hidden = true;
  const open = document.createElement('a');
  open.className = 'reference-open';
  open.target = '_blank';
  open.textContent = 'Open';
  const clear = document.createElement('button');
  clear.type = 'button';
  clear.className = 'reference-clear';
  clear.setAttribute('aria-label', 'Clear selection');
  clear.textContent = '×';
  const hadFocus = document.activeElement === value;
  value.type = 'hidden';
  value.removeAttribute('list');
  picker.prepend(search);
  picker.append(clear, open, list);

  let options = [];
  let active = -1;
  let request = 0;
  let timer;
  const label = id => referenceLabels[id] ?? id;
  const showSelection = () => {
    search.value = value.value ? label(value.value) : '';
    open.hidden = clear.hidden = !value.value;
    open.href = `/admin/records/${encodeURIComponent(value.value)}/edit`;
    picker.classList.toggle('has-value', value.value !== '');
  };
  const close = () => {
    list.hidden = true;
    search.setAttribute('aria-expanded', 'false');
    search.removeAttribute('aria-activedescendant');
    active = -1;
  };
  const highlight = index => {
    active = index;
    list.querySelectorAll('[role=option]').forEach((item, position) => {
      item.setAttribute('aria-selected', String(position === index));
      if (position === index) {
        search.setAttribute('aria-activedescendant', item.id);
        item.scrollIntoView({ block: 'nearest' });
      }
    });
  };
  const choose = option => {
    value.value = option.id;
    referenceLabels[option.id] = option.label;
    close();
    showSelection();
    value.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const taken = () => {
    const group = picker.closest('[data-collection]');
    if (!group?.querySelector(':scope > [data-relation-state]')) return new Set();
    return new Set(Array.from(group.querySelectorAll('[data-reference-value]'))
      .filter(input => input !== value && input.value)
      .map(input => input.value));
  };
  const render = () => {
    list.replaceChildren();
    if (!options.length) {
      const empty = document.createElement('li');
      empty.className = 'reference-empty';
      empty.textContent = 'No matching records';
      list.append(empty);
    }
    options.forEach((option, index) => {
      const item = document.createElement('li');
      item.id = `${listId}-${index}`;
      item.setAttribute('role', 'option');
      item.setAttribute('aria-selected', 'false');
      const name = document.createElement('span');
      name.textContent = option.label;
      item.append(name);
      if (option.label !== option.id) {
        const id = document.createElement('small');
        id.textContent = option.id.slice(0, 8);
        item.append(id);
      }
      item.addEventListener('mousedown', event => event.preventDefault());
      item.addEventListener('click', () => choose(option));
      list.append(item);
    });
    list.hidden = false;
    search.setAttribute('aria-expanded', 'true');
    highlight(options.length ? 0 : -1);
  };
  const load = async () => {
    const current = ++request;
    const query = search.value === label(value.value) ? '' : search.value;
    try {
      const response = await fetch(`/admin/${encodeURIComponent(picker.dataset.referenceType)}/options?q=${encodeURIComponent(query)}`,
        { headers: { Accept: 'application/json' } });
      if (!response.ok) throw new Error(response.status);
      const exclude = taken();
      const found = (await response.json()).filter(option => !exclude.has(option.id));
      if (current !== request || document.activeElement !== search) return;
      options = found;
      render();
    } catch {
      if (current === request) { options = []; render(); }
    }
  };

  search.addEventListener('focus', () => { search.select(); load(); });
  search.addEventListener('input', () => {
    clearTimeout(timer);
    timer = setTimeout(load, 150);
  });
  search.addEventListener('keydown', event => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (list.hidden) return load();
      if (options.length) highlight((active + (event.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length);
    } else if (event.key === 'Enter' && !list.hidden) {
      event.preventDefault();
      if (options[active]) choose(options[active]);
    } else if (event.key === 'Escape' && !list.hidden) {
      event.preventDefault();
      close();
      showSelection();
    }
  });
  search.addEventListener('blur', () => {
    clearTimeout(timer);
    request++;
    if (search.value.trim() === '') value.value = '';
    close();
    showSelection();
  });
  clear.addEventListener('click', () => {
    value.value = '';
    value.dispatchEvent(new Event('change', { bubbles: true }));
    showSelection();
    search.focus();
  });
  showSelection();
  if (hadFocus) search.focus();
}

document.querySelectorAll('[data-reference-picker]').forEach(enhanceReference);
new MutationObserver(records => {
  for (const record of records) {
    for (const node of record.addedNodes) {
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      if (node.matches('[data-reference-picker]')) enhanceReference(node);
      node.querySelectorAll('[data-reference-picker]').forEach(enhanceReference);
    }
  }
}).observe(document.body, { childList: true, subtree: true });

root.dataset.choiceOrdering = '';

document.addEventListener('click', event => {
  const button = event.target.closest('button[data-choice-move]');
  if (!button) return;
  const row = button.closest('li');
  const list = row.parentElement;
  if (button.dataset.choiceMove === 'up' && row.previousElementSibling) {
    list.insertBefore(row, row.previousElementSibling);
  } else if (button.dataset.choiceMove === 'down' && row.nextElementSibling) {
    list.insertBefore(row.nextElementSibling, row);
  }
  Array.from(list.children).forEach((choice, index) => {
    const input = choice.querySelector('input');
    input.name = input.name.replace(/\.\d+$/, `.${index}`);
  });
  button.focus();
});
const slugCharacters = {
  'ß': 'ss',
  'æ': 'ae',
  'ø': 'o',
  'đ': 'd',
  'ð': 'd',
  'þ': 'th',
  'ł': 'l',
  'œ': 'oe',
  'ı': 'i',
};

function slugify(value) {
  const transliterated = value
    .toLowerCase()
    .normalize('NFKD')
    .replace(/\p{Mark}/gu, '')
    .split('')
    .map(character => slugCharacters[character] || character)
    .join('');
  return transliterated.replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
}

document.querySelectorAll('[data-slug-source]').forEach(slug => {
  const form = slug.closest('form');
  const source = Array.from(form.querySelectorAll('[name]')).find(
    input => input.name === slug.dataset.slugSource,
  );
  if (!source) return;
  let manual = slug.value !== '';
  const update = () => {
    slug.value = slugify(source.value);
  };
  slug.addEventListener('input', () => {
    manual = slug.value !== '';
    if (!manual) update();
  });
  source.addEventListener('input', () => {
    if (!manual) update();
  });
  form.addEventListener('formdata', event => {
    if (!manual) event.formData.set(slug.name, '');
  });
  const generate = slug.parentElement.querySelector('[data-slug-generate]');
  if (generate) {
    generate.hidden = false;
    generate.addEventListener('click', () => {
      update();
      manual = slug.value !== '';
      slug.focus();
    });
  }
  if (!manual) update();
});

document.addEventListener('click', async event => {
  const fold = event.target.closest('[data-json-fold]');
  const copy = event.target.closest('[data-json-copy]');
  const dialog = (fold ?? copy)?.closest('dialog');
  if (!dialog) return;
  if (fold) {
    const open = fold.dataset.jsonFold === 'open';
    dialog.querySelectorAll('[data-json-tree] details').forEach((node, index) => {
      node.open = open || index === 0;
    });
    return;
  }
  const source = dialog.querySelector('[data-json-source]').textContent;
  const label = copy.textContent;
  try {
    await navigator.clipboard.writeText(JSON.stringify(JSON.parse(source), null, 2));
    copy.textContent = 'Copied';
  } catch {
    copy.textContent = 'Copy failed';
  }
  setTimeout(() => { copy.textContent = label; }, 1500);
});

// Publishing panel: unsaved-change state, shortcuts and notices (ADR 0043).
const editorForm = document.querySelector('[data-editor-form]');
const publishPanel = document.querySelector('[data-publish-panel]');
if (editorForm && publishPanel) {
  const statusText = publishPanel.querySelector('[data-status-text]');
  let dirty = false;
  let submitting = false;
  const markDirty = () => {
    if (dirty) return;
    dirty = true;
    publishPanel.dataset.dirty = '';
    statusText.textContent = 'Unsaved changes';
    document.querySelectorAll('[data-save-draft]').forEach(button => { button.disabled = false; });
    const hidden = publishPanel.querySelector('[data-publish-when-dirty]');
    if (hidden) hidden.hidden = false;
  };
  if (publishPanel.dataset.status === 'published') {
    document.querySelectorAll('[data-save-draft]').forEach(button => { button.disabled = true; });
  }
  editorForm.addEventListener('input', markDirty);
  editorForm.addEventListener('change', markDirty);
  editorForm.addEventListener('click', event => {
    if (event.target.closest('[data-collection-action], [data-choice-move]')) markDirty();
  });
  editorForm.addEventListener('submit', () => { submitting = true; });
  window.addEventListener('beforeunload', event => {
    if (dirty && !submitting) event.preventDefault();
  });
  document.addEventListener('keydown', event => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    const key = event.key.toLowerCase();
    const submitter = key === 's' ? document.querySelector('[data-save-draft]')
      : key === 'enter' ? publishPanel.querySelector('[data-publish]') : null;
    if (!submitter) return;
    event.preventDefault();
    if (submitter.disabled || submitter.closest('[hidden]')) return;
    editorForm.requestSubmit(submitter);
  });
}

const notices = {
  saved: 'Draft saved',
  published: 'Published',
  unpublished: 'Unpublished. The draft is kept.',
  discarded: 'Changes discarded',
};
const noticeKey = new URLSearchParams(location.search).get('notice');
if (notices[noticeKey]) {
  const notice = document.createElement('div');
  notice.className = 'admin-notice';
  notice.setAttribute('role', 'status');
  notice.textContent = notices[noticeKey];
  document.body.append(notice);
  setTimeout(() => notice.remove(), 4000);
  const url = new URL(location.href);
  url.searchParams.delete('notice');
  history.replaceState(null, '', url);
}
