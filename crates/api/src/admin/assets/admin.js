const root = document.documentElement;
const systemTheme = matchMedia('(prefers-color-scheme: dark)');

function savedTheme() {
  try {
    return localStorage.getItem('seder-theme');
  } catch {
    return null;
  }
}

function saveTheme(theme) {
  try {
    localStorage.setItem('seder-theme', theme);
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

document.addEventListener('click', event => {
  const button = event.target.closest('button[data-collection-action]');
  if (!button) return;
  const group = button.closest('[data-collection]');
  const items = group.querySelector('[data-collection-items]');
  const action = button.dataset.collectionAction;
  if (action === 'add' && items.children.length < Number(group.dataset.limit)) {
    const index = group.dataset.nextIndex++;
    const fragment = group.querySelector('template').content.cloneNode(true);
    fragment.querySelector('[data-collection-item]').dataset.collectionIndex = index;
    fragment.querySelectorAll('[name]').forEach(input => {
      input.name = input.name.replaceAll('__INDEX__', index);
    });
    items.append(fragment);
  } else if (action === 'remove') {
    button.closest('[data-collection-item]').remove();
  } else if (action === 'up') {
    const row = button.closest('[data-collection-item]');
    if (row.previousElementSibling) items.insertBefore(row, row.previousElementSibling);
  } else if (action === 'down') {
    const row = button.closest('[data-collection-item]');
    if (row.nextElementSibling) items.insertBefore(row.nextElementSibling, row);
  }
  group.querySelector('[data-collection-action="add"]').disabled =
    items.children.length >= Number(group.dataset.limit);
});

document.querySelectorAll('form').forEach(form => form.addEventListener('submit', () => {
  form.querySelectorAll('[data-collection]').forEach(group => {
    const prefix = group.dataset.fieldName;
    group.querySelectorAll('[data-collection-item]').forEach((row, index) => {
      const oldIndex = row.dataset.collectionIndex;
      row.querySelectorAll('[name]').forEach(input => {
        input.name = input.name.replace(`${prefix}.${oldIndex}.`, `${prefix}.${index}.`);
      });
    });
  });
}));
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
  if (!manual) update();
});
