const studio = document.querySelector('[data-studio]');
const stories = [...studio.querySelectorAll('[data-story]')];
const links = [...studio.querySelectorAll('[data-story-link]')];
const filter = studio.querySelector('[data-filter]');
const menu = studio.querySelector('[data-menu]');
const defaults = new Map(stories.map(story => [story, story.querySelector('[data-specimen]').innerHTML]));
let active;

function showStory(moveFocus = false) {
  const hash = location.hash.slice(1);
  active = stories.find(story => story.id === hash) ?? stories.find(story => story.id === 'button');
  for (const story of stories) story.hidden = story !== active;
  for (const link of links) {
    if (link.hash === '#' + active.id) {
      link.setAttribute('aria-current', 'page');
      link.closest('[data-story-group]').open = true;
    } else {
      link.removeAttribute('aria-current');
    }
  }
  studio.classList.remove('studio--nav-open');
  menu.setAttribute('aria-expanded', 'false');
  if (moveFocus) {
    window.scrollTo(0, 0);
    active.querySelector('h1').focus({ preventScroll: true });
  }
  renderSource(active);
}

function filterNavigation() {
  const term = filter.value.trim().toLowerCase();
  for (const group of studio.querySelectorAll('[data-story-group]')) {
    const matchesGroup = group.querySelector('[data-group-name]').textContent.toLowerCase().includes(term);
    const rows = [...group.querySelectorAll('li')];
    for (const row of rows) {
      row.hidden = !matchesGroup && !row.textContent.toLowerCase().includes(term);
    }
    group.hidden = rows.every(row => row.hidden);
    group.open = term ? !group.hidden : group.querySelector('[aria-current=page]') !== null;
  }
  studio.querySelector('[data-no-results]').hidden = links.some(link => !link.closest('li').hidden);
}

function specimenTarget(specimen, action) {
  const marked = specimen.querySelector('[data-sample]');
  if (marked) return marked;
  if (action === 'disabled' || action === 'required') {
    return specimen.querySelector('input:not([type="hidden"]), select, textarea, button, fieldset');
  }
  return specimen.firstElementChild;
}

function updateControl(story, control) {
  const specimen = story.querySelector('[data-specimen]');
  const { control: action } = control.dataset;
  const target = specimenTarget(specimen, action);
  if (!target) return;
  switch (action) {
    case 'class':
      target.classList.remove(...[...control.options].map(option => option.value).filter(Boolean));
      if (control.value) target.classList.add(control.value);
      break;
    case 'disabled':
    case 'checked':
    case 'required':
      target[action] = control.checked;
      if (action === 'required') {
        target.closest('.field')?.querySelector('.required-mark')?.toggleAttribute('hidden', !control.checked);
      }
      break;
    case 'type':
      target.type = control.value;
      break;
    case 'value':
      target.value = control.value;
      break;
    case 'label':
      target.querySelector('span').textContent = control.value || control.defaultValue;
      break;
    case 'variant':
      specimen.querySelectorAll(':scope > [data-variant]').forEach(variant => {
        variant.hidden = variant.dataset.variant !== control.value;
      });
      break;
    case 'list':
      specimen.innerHTML = defaults.get(story);
      if (control.value === 'empty') {
        specimen.querySelector('[data-collection-items]').replaceChildren();
        specimen.querySelector('[data-collection]').dataset.nextIndex = '0';
      }
      break;
  }
}

function formatMarkup(element, indent = '') {
  const html = element.outerHTML;
  const children = element.matches('template') ? element.content.children : element.children;
  if (children.length === 0 || element.localName === 'textarea'
      || [...element.childNodes].some(node => node.nodeType === 3 && node.textContent.trim())) {
    return indent + html;
  }
  const start = html.indexOf('>') + 1;
  const end = html.lastIndexOf('</');
  const nested = [...children].map(child => formatMarkup(child, indent + '  '));
  return [indent + html.slice(0, start), ...nested, indent + html.slice(end)].join('\n');
}

function renderSource(story) {
  const live = story.querySelector('[data-specimen]');
  const copy = live.cloneNode(true);
  const controls = 'input, select, textarea, dialog';
  const originals = live.querySelectorAll(controls);
  copy.querySelectorAll(controls).forEach((element, index) => {
    const original = originals[index];
    if (element.matches('input[type=checkbox], input[type=radio]')) {
      element.toggleAttribute('checked', original.checked);
    } else if (element.matches('input:not([type=file])')) {
      if (original.value) element.setAttribute('value', original.value);
      else element.removeAttribute('value');
    } else if (element.matches('select')) {
      [...element.options].forEach((option, i) => option.toggleAttribute('selected', original.options[i].selected));
    } else if (element.matches('textarea')) {
      element.textContent = original.value;
    } else if (element.matches('dialog')) {
      element.toggleAttribute('open', original.open);
    }
  });
  copy.querySelectorAll('[data-sample]').forEach(element => element.removeAttribute('data-sample'));
  const code = [...copy.children].map(element => formatMarkup(element)).join('\n');
  const source = story.querySelector('[data-source]');
  source.replaceChildren(...code.split(/(<\/?[a-z][\w-]*[^\n]*?>)/gi).filter(Boolean).map(part => {
    if (!part.startsWith('<')) return document.createTextNode(part);
    const tag = document.createElement('span');
    tag.className = 'source-tag';
    tag.textContent = part;
    return tag;
  }));
}


filter.addEventListener('input', filterNavigation);
window.addEventListener('hashchange', () => showStory(true));
studio.classList.add('studio--enhanced');
showStory();

studio.addEventListener('input', event => {
  const story = event.target.closest('[data-story]');
  if (!story) return;
  if (event.target.matches('[data-control="label"]')) updateControl(story, event.target);
  if (!event.target.matches('[data-control]') || event.target.matches('[data-control="label"]')) {
    renderSource(story);
  }
});
studio.addEventListener('change', event => {
  const control = event.target.closest('[data-control]');
  if (!control) return;
  const story = control.closest('[data-story]');
  updateControl(story, control);
  renderSource(story);
});
studio.addEventListener('keyup', event => {
  const story = event.target.closest('[data-story]');
  if (story && event.target.closest('[role=tab]')) renderSource(story);
});
studio.addEventListener('click', async event => {
  if (event.target.closest('[data-menu]')) {
    menu.setAttribute('aria-expanded', String(studio.classList.toggle('studio--nav-open')));
    return;
  }
  if (event.target.closest('[data-story-link]')?.hash === location.hash) showStory(true);
  const trigger = event.target.closest('button');
  const story = trigger?.closest('[data-story]');
  if (!story) return;
  const specimen = story.querySelector('[data-specimen]');
  if (trigger.matches('[data-width]')) {
    story.querySelector('.studio-preview').dataset.previewWidth = trigger.dataset.width;
    for (const button of story.querySelectorAll('[data-width]')) {
      button.setAttribute('aria-pressed', String(button === trigger));
    }
  } else if (trigger.matches('[data-reset]')) {
    specimen.innerHTML = defaults.get(story);
    for (const control of story.querySelectorAll('[data-control]')) {
      if (control.matches('select')) control.selectedIndex = 0;
      else if (control.matches('input[type=checkbox]')) control.checked = control.defaultChecked;
      else control.value = control.defaultValue;
    }
  } else if (trigger.matches('[data-copy]')) {
    renderSource(story);
    const source = story.querySelector('[data-source]');
    const status = story.querySelector('[data-copy-status]');
    try {
      await navigator.clipboard.writeText(source.textContent);
      trigger.textContent = 'Copied';
      status.textContent = 'HTML copied.';
      setTimeout(() => { trigger.textContent = 'Copy HTML'; }, 1400);
    } catch {
      const selection = window.getSelection();
      const range = document.createRange();
      range.selectNodeContents(source);
      selection.removeAllRanges();
      selection.addRange(range);
      status.textContent = 'HTML selected. Use your keyboard to copy.';
    }
    return;
  }
  // The shared collection handler changes the specimen later in the same click event.
  requestAnimationFrame(() => renderSource(story));
});
studio.addEventListener('toggle', event => {
  const story = event.target.closest('[data-story]');
  if (story && story === active) renderSource(story);
}, true);
