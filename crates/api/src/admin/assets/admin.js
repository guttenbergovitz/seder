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

function showRelationLabel(input) {
  const label = input.closest('[data-collection-item]').querySelector('[data-relation-label]');
  const option = Array.from(input.list?.options ?? []).find(option => option.value === input.value);
  label.textContent = option && option.label !== input.value ? option.label : '';
}

document.querySelectorAll('[data-relation-input]').forEach(showRelationLabel);
for (const eventName of ['input', 'change', 'focusin']) {
  document.addEventListener(eventName, event => {
    if (event.target.matches('[data-relation-input]')) showRelationLabel(event.target);
  });
}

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
