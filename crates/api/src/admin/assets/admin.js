const root = document.documentElement;

// Only a source creates records in its collection (ADR 0102).
function isFilledBySource(type) {
  const types = document.querySelector('[data-source-types]')?.dataset.sourceTypes ?? '';
  return types.split(' ').includes(type);
}

// The folder a picker's filter restricts it to, if any (ADR 0086 follow-up).
function folderOf(filterJson) {
  try {
    return JSON.parse(filterJson || '{}').folder || '';
  } catch {
    return '';
  }
}

function saveTheme(theme) {
  try {
    localStorage.setItem(root.dataset.themeKey, theme);
  } catch {}
}

function syncThemeButtons() {
  const current = root.dataset.theme || 'royal';
  document.querySelectorAll('[data-theme-choice]').forEach(btn => {
    btn.setAttribute('aria-pressed', String(btn.dataset.themeChoice === current));
  });
}
syncThemeButtons();

document.addEventListener('click', event => {
  const choice = event.target.closest('[data-theme-choice]');
  if (!choice) return;
  const theme = choice.dataset.themeChoice;
  root.dataset.theme = theme;
  saveTheme(theme);
  syncThemeButtons();
});

const navigation = document.querySelector('.admin-navigation');
const navigationGroups = document.querySelectorAll('[data-nav-group]');
const wideNavigation = matchMedia('(min-width: 801px)');

navigationGroups.forEach(group => {
  try {
    const saved = localStorage.getItem(`seder-nav-${group.dataset.navGroup}`);
    if (saved !== null && !group.hasAttribute('data-nav-active')) {
      group.open = saved === 'open';
    }
  } catch {}
  group.querySelector(':scope > summary').addEventListener('click', () => {
    try {
      localStorage.setItem(`seder-nav-${group.dataset.navGroup}`, group.open ? 'closed' : 'open');
    } catch {}
  });
});

wideNavigation.addEventListener('change', event => {
  if (event.matches && navigation) navigation.open = true;
});

const adminShell = document.querySelector('.admin-shell');
const recordLayer = document.querySelector('[data-nav-layer="records"]');
const typeLinks = document.querySelectorAll('[data-nav-type]');
const typeGroup = document.querySelector('[data-nav-group="content"]');
const layerTitle = recordLayer?.querySelector('[data-nav-layer-title]');
const layerCount = recordLayer?.querySelector('[data-nav-layer-count]');
const layerNewLink = recordLayer?.querySelector('[data-nav-new]');
const layerAllLink = recordLayer?.querySelector('[data-nav-all]');
const layerSearch = recordLayer?.querySelector('[data-nav-search]');
const recordItems = recordLayer?.querySelector('[data-nav-records]');
const paneRestoreButton = document.querySelector('[data-nav-pane-expand]');
const paneRestoreLabel = paneRestoreButton?.querySelector('[data-nav-pane-expand-label]');

const NAV_TYPE_KEY = 'seder-nav-record-type';
const NAV_PANE_COLLAPSED_KEY = 'seder-records-pane-collapsed';
let activeNavType = null;
let navFetchController = null;
let navSearchTimer = null;

function isRecordPaneCollapsed() {
  try {
    return localStorage.getItem(NAV_PANE_COLLAPSED_KEY) === 'true';
  } catch {
    return false;
  }
}

function setRecordPaneCollapsed(collapsed) {
  try {
    localStorage.setItem(NAV_PANE_COLLAPSED_KEY, collapsed ? 'true' : 'false');
  } catch {}
  if (!recordLayer || !activeNavType) return;
  recordLayer.hidden = collapsed;
  if (adminShell) {
    adminShell.dataset.recordsPane = collapsed ? 'collapsed' : 'open';
  }
  if (paneRestoreButton) {
    paneRestoreButton.hidden = !collapsed;
  }
}

async function loadRecordItems(type, query = '') {
  if (!recordItems) return;
  navFetchController?.abort();
  navFetchController = new AbortController();
  const params = new URLSearchParams({ limit: '30' });
  if (query.trim()) params.set('q', query.trim());
  recordItems.innerHTML = '<p class="nav-record-loading">Loading records…</p>';
  try {
    const response = await fetch(`/admin/${encodeURIComponent(type)}/navigation?${params}`, {
      headers: { Accept: 'text/html' },
      credentials: 'same-origin',
      signal: navFetchController.signal,
    });
    if (!response.ok) throw new Error('Could not load records');
    recordItems.innerHTML = await response.text();
    const list = recordItems.querySelector('[data-total]');
    if (layerCount && list) {
      const total = Number(list.dataset.total || '0');
      layerCount.textContent = `${total}`;
    }
    const currentRecord = document.querySelector('[data-nav-current-record]');
    recordItems.querySelectorAll('a.nav-record').forEach(item => {
      const id = item.pathname.split('/').filter(Boolean).at(-2);
      if (currentRecord?.dataset.recordId === id) item.setAttribute('aria-current', 'page');
      item.addEventListener('click', event => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        window.location.assign(item.href);
      });
    });
  } catch (error) {
    if (error?.name === 'AbortError') return;
    recordItems.innerHTML = '<p class="nav-record-loading" role="status">Could not load records.</p>';
  }
}

async function openRecordLayer(link, { expand = true } = {}) {
  if (!recordLayer || !typeGroup || !layerTitle || !recordItems) return;
  const type = link.pathname.split('/').filter(Boolean).at(-1);
  const title = link.querySelector('span')?.textContent?.trim() || type;
  const switchedType = activeNavType !== type;
  activeNavType = type;
  try {
    sessionStorage.setItem(NAV_TYPE_KEY, type);
  } catch {}
  typeLinks.forEach(item => {
    item.classList.toggle('is-pane-active', item === link);
  });
  layerTitle.textContent = title;
  if (paneRestoreLabel) paneRestoreLabel.textContent = title;
  if (layerCount) layerCount.textContent = '';
  if (layerNewLink) {
    layerNewLink.href = `/admin/${encodeURIComponent(type)}/new`;
    layerNewLink.hidden = isFilledBySource(type);
  }
  if (layerAllLink) layerAllLink.href = `/admin/${encodeURIComponent(type)}`;
  if (switchedType && layerSearch) layerSearch.value = '';
  const collapsed = expand ? false : isRecordPaneCollapsed();
  setRecordPaneCollapsed(collapsed);
  await loadRecordItems(type, layerSearch?.value || '');
}

function showTypeLayer() {
  if (!recordLayer || !typeGroup) return;
  navFetchController?.abort();
  activeNavType = null;
  recordLayer.hidden = true;
  typeGroup.hidden = false;
  typeLinks.forEach(item => item.classList.remove('is-pane-active'));
  if (adminShell) delete adminShell.dataset.recordsPane;
  if (paneRestoreButton) paneRestoreButton.hidden = true;
  try {
    sessionStorage.removeItem(NAV_TYPE_KEY);
  } catch {}
}

typeLinks.forEach(link => link.addEventListener('click', event => {
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  openRecordLayer(link, { expand: true });
}));

document.addEventListener('click', event => {
  const link = event.target.closest('a[href]');
  if (!link || link.matches('[data-nav-type], .nav-record, [data-nav-new], [data-nav-all]')) return;
  try {
    sessionStorage.removeItem(NAV_TYPE_KEY);
  } catch {}
});

recordLayer?.querySelector('[data-nav-back]')?.addEventListener('click', () => {
  showTypeLayer();
});

recordLayer?.querySelector('[data-nav-pane-collapse]')?.addEventListener('click', () => {
  setRecordPaneCollapsed(true);
});

paneRestoreButton?.addEventListener('click', () => {
  setRecordPaneCollapsed(false);
  layerSearch?.focus();
});

layerSearch?.addEventListener('input', () => {
  if (!activeNavType) return;
  clearTimeout(navSearchTimer);
  const query = layerSearch.value;
  navSearchTimer = setTimeout(() => {
    loadRecordItems(activeNavType, query);
  }, 180);
});

if (typeGroup) {
  const currentRecord = document.querySelector('[data-nav-current-record]');
  let rememberedType;
  try {
    rememberedType = sessionStorage.getItem(NAV_TYPE_KEY);
  } catch {}
  const selectedType = currentRecord?.dataset.recordType || rememberedType;
  const link = [...typeLinks].find(item => item.pathname.endsWith(`/${selectedType}`));
  if (link) openRecordLayer(link, { expand: false });
  else showTypeLayer();
}

{
  const railForm = document.querySelector('[data-editor-form]');
  const railToggles = document.querySelectorAll('[data-rail-toggle]');
  const EDITOR_RAIL_COLLAPSED_KEY = 'seder-editor-rail-collapsed';

  function applyEditorRailState(collapsed) {
    if (!railForm) return;
    railForm.dataset.railCollapsed = collapsed ? 'true' : 'false';
    railToggles.forEach(button => {
      button.setAttribute('aria-expanded', String(!collapsed));
      const label = button.querySelector('[data-rail-toggle-label]');
      if (label) label.textContent = collapsed ? 'Show publishing' : 'Hide publishing';
    });
  }

  if (railForm && railToggles.length > 0) {
    let savedCollapsed = false;
    try {
      savedCollapsed = localStorage.getItem(EDITOR_RAIL_COLLAPSED_KEY) === 'true';
    } catch {}
    applyEditorRailState(savedCollapsed);
    railToggles.forEach(button => {
      button.addEventListener('click', () => {
        const next = railForm.dataset.railCollapsed !== 'true';
        try {
          localStorage.setItem(EDITOR_RAIL_COLLAPSED_KEY, next ? 'true' : 'false');
        } catch {}
        applyEditorRailState(next);
      });
    });
  }
}

{
  const shell = document.querySelector('.admin-shell');
  const sidebar = document.querySelector('.admin-sidebar');
  const collapseBtn = document.querySelector('[data-sidebar-collapse]');
  const SIDEBAR_COLLAPSED_KEY = 'seder-sidebar-collapsed';

  let tooltip = null;
  function ensureTooltip() {
    if (!tooltip) {
      tooltip = document.createElement('div');
      tooltip.className = 'ui-tooltip';
      tooltip.setAttribute('role', 'tooltip');
      tooltip.hidden = true;
      document.body.appendChild(tooltip);
    }
    return tooltip;
  }

  function hideTooltip() {
    if (!tooltip) return;
    tooltip.classList.remove('is-visible');
    tooltip.hidden = true;
  }

  function showTooltip(target) {
    if (!shell || shell.dataset.sidebarCollapsed !== 'true' || !wideNavigation.matches) return;
    const text = target.getAttribute('data-tooltip');
    if (!text) return;
    const tip = ensureTooltip();
    tip.textContent = text;
    tip.hidden = false;
    const rect = target.getBoundingClientRect();
    const tipRect = tip.getBoundingClientRect();
    const top = Math.max(8, Math.min(window.innerHeight - tipRect.height - 8, rect.top + (rect.height - tipRect.height) / 2));
    tip.style.left = `${Math.round(rect.right + 10)}px`;
    tip.style.top = `${Math.round(top)}px`;
    requestAnimationFrame(() => tip.classList.add('is-visible'));
  }

  function syncNavGroupsForRail(collapsed) {
    navigationGroups.forEach(group => {
      if (collapsed) {
        group.open = true;
        return;
      }
      if (group.hasAttribute('data-nav-active')) {
        group.open = true;
        return;
      }
      try {
        const saved = localStorage.getItem(`seder-nav-${group.dataset.navGroup}`);
        group.open = saved === null ? true : saved === 'open';
      } catch {
        group.open = true;
      }
    });
  }

  function applySidebarCollapsed(collapsed) {
    if (!shell) return;
    shell.dataset.sidebarCollapsed = collapsed ? 'true' : 'false';
    if (collapseBtn) {
      const label = collapsed ? 'Expand sidebar' : 'Collapse sidebar';
      collapseBtn.setAttribute('aria-expanded', String(!collapsed));
      collapseBtn.setAttribute('aria-label', label);
      collapseBtn.setAttribute('data-tooltip', label);
    }
    syncNavGroupsForRail(collapsed);
    hideTooltip();
  }

  if (shell && collapseBtn) {
    let collapsed = false;
    try {
      collapsed = localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === 'true';
    } catch {}
    applySidebarCollapsed(collapsed);
    collapseBtn.addEventListener('click', () => {
      const next = shell.dataset.sidebarCollapsed !== 'true';
      try {
        localStorage.setItem(SIDEBAR_COLLAPSED_KEY, next ? 'true' : 'false');
      } catch {}
      applySidebarCollapsed(next);
    });
  }

  if (sidebar) {
    sidebar.addEventListener('pointerover', event => {
      const target = event.target.closest('[data-tooltip]');
      if (!target || !sidebar.contains(target)) return;
      showTooltip(target);
    });
    sidebar.addEventListener('pointerout', event => {
      const target = event.target.closest('[data-tooltip]');
      if (!target) return;
      if (event.relatedTarget && target.contains(event.relatedTarget)) return;
      hideTooltip();
    });
    sidebar.addEventListener('focusin', event => {
      const target = event.target.closest('[data-tooltip]');
      if (!target || !sidebar.contains(target)) return;
      showTooltip(target);
    });
    sidebar.addEventListener('focusout', () => hideTooltip());
    sidebar.addEventListener('click', () => hideTooltip());
    document.querySelector('.admin-navigation')?.addEventListener('scroll', hideTooltip, { passive: true });
    document.addEventListener('keydown', event => {
      if (event.key === 'Escape') hideTooltip();
    });
  }

  const resizeConfigs = {
    sidebar: {
      cssVar: '--sidebar-width',
      storageKey: 'seder-sidebar-width',
      min: 220,
      max: 420,
      defaultWidth: 280,
    },
    'nav-pane': {
      cssVar: '--nav-pane-width',
      storageKey: 'seder-nav-pane-width',
      min: 240,
      max: 440,
      defaultWidth: 312,
    },
  };

  function applySavedWidth(config) {
    if (!shell) return;
    try {
      const raw = Number(localStorage.getItem(config.storageKey));
      if (Number.isFinite(raw) && raw >= config.min && raw <= config.max) {
        shell.style.setProperty(config.cssVar, `${Math.round(raw)}px`);
      }
    } catch {}
  }

  if (shell) {
    Object.values(resizeConfigs).forEach(applySavedWidth);
    document.querySelectorAll('[data-resize-target]').forEach(handle => {
      const config = resizeConfigs[handle.dataset.resizeTarget];
      if (!config) return;
      const pane = handle.parentElement;
      const setWidth = width => {
        const clamped = Math.round(Math.min(config.max, Math.max(config.min, width)));
        shell.style.setProperty(config.cssVar, `${clamped}px`);
        try {
          localStorage.setItem(config.storageKey, String(clamped));
        } catch {}
      };

      handle.addEventListener('pointerdown', event => {
        if (event.button !== 0 || !pane) return;
        event.preventDefault();
        handle.classList.add('is-resizing');
        handle.setPointerCapture(event.pointerId);
        const startX = event.clientX;
        const startWidth = pane.getBoundingClientRect().width;
        const onMove = moveEvent => {
          setWidth(startWidth + (moveEvent.clientX - startX));
        };
        const onEnd = () => {
          handle.classList.remove('is-resizing');
          handle.removeEventListener('pointermove', onMove);
          handle.removeEventListener('pointerup', onEnd);
          handle.removeEventListener('pointercancel', onEnd);
        };
        handle.addEventListener('pointermove', onMove);
        handle.addEventListener('pointerup', onEnd);
        handle.addEventListener('pointercancel', onEnd);
      });

      handle.addEventListener('dblclick', () => {
        shell.style.removeProperty(config.cssVar);
        try {
          localStorage.removeItem(config.storageKey);
        } catch {}
      });

      handle.addEventListener('keydown', event => {
        if (!pane) return;
        const current = pane.getBoundingClientRect().width;
        if (event.key === 'ArrowRight') {
          event.preventDefault();
          setWidth(current + 16);
        } else if (event.key === 'ArrowLeft') {
          event.preventDefault();
          setWidth(current - 16);
        } else if (event.key === 'Home') {
          event.preventDefault();
          setWidth(config.defaultWidth);
        }
      });
    });
  }
}

function renameOrderedInputs(scope, from, to) {
  const rename = value => value.startsWith(from) ? to + value.slice(from.length) : value;
  scope.querySelectorAll('[name]').forEach(input => {
    input.name = rename(input.name);
  });
  scope.querySelectorAll('[data-field-name]').forEach(group => {
    group.dataset.fieldName = rename(group.dataset.fieldName);
  });
  // Keep the labels and descriptions attached when a template is cloned or renumbered.
  for (const attribute of ['id', 'for', 'aria-labelledby', 'aria-describedby', 'aria-controls']) {
    scope.querySelectorAll(`[${attribute}]`).forEach(element => {
      const references = element.getAttribute(attribute).split(/\s+/).map(rename);
      element.setAttribute(attribute, references.join(' '));
    });
  }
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
  group.dispatchEvent(new Event('change', { bubbles: true }));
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
// Details of records found by a picker or listed by the page, by ID.
const referenceDetails = {};
let referenceCount = 0;

function copyFieldFeedback(from, to) {
  for (const attribute of ['aria-describedby', 'aria-invalid']) {
    if (from.hasAttribute(attribute)) to.setAttribute(attribute, from.getAttribute(attribute));
  }
}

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
  // Media pickers show the chosen file; non-images hide the broken preview.
  const isMedia = /^media(:|$)/.test(picker.dataset.referenceType);
  const preview = document.createElement('img');
  preview.className = 'reference-thumb';
  preview.alt = '';
  preview.hidden = true;
  preview.addEventListener('error', () => { preview.hidden = true; });
  const uploadButton = isMedia ? document.createElement('button') : null;
  if (uploadButton) {
    uploadButton.type = 'button';
    uploadButton.className = 'button button-secondary button-small reference-upload';
    uploadButton.textContent = 'Upload';
    uploadButton.setAttribute('aria-haspopup', 'dialog');
  }
  // Depth-1 inline record creation/editing for non-media references (ADR 0068).
  const allowInlineRecord = !isMedia && !picker.closest('[data-record-drawer]') && Boolean(document.querySelector('[data-record-drawer]'));
  const createButton = allowInlineRecord ? document.createElement('button') : null;
  const editButton = allowInlineRecord ? document.createElement('button') : null;
  if (createButton && editButton) {
    createButton.type = 'button';
    createButton.className = 'button button-secondary button-small reference-inline-action';
    createButton.textContent = 'New';
    createButton.hidden = isFilledBySource(picker.dataset.referenceType);
    createButton.setAttribute('aria-haspopup', 'dialog');
    editButton.type = 'button';
    editButton.className = 'button button-secondary button-small reference-inline-action';
    editButton.textContent = 'Edit';
    editButton.setAttribute('aria-haspopup', 'dialog');
  }
  if (isMedia) picker.classList.add('reference-picker--media');
  search.id = value.id;
  value.removeAttribute('id');
  copyFieldFeedback(value, search);
  const hadFocus = document.activeElement === value;
  value.type = 'hidden';
  value.removeAttribute('list');
  picker.prepend(search);
  if (isMedia) picker.prepend(preview);
  picker.append(clear, open);
  if (uploadButton) picker.append(uploadButton);
  if (editButton) picker.append(editButton);
  if (createButton) picker.append(createButton);
  picker.append(list);

  let options = [];
  let active = -1;
  let request = 0;
  let timer;
  const label = id => referenceLabels[id] ?? id;
  const showSelection = () => {
    search.value = value.value ? label(value.value) : '';
    open.hidden = clear.hidden = !value.value;
    if (editButton) editButton.hidden = !value.value;
    open.href = `/admin/records/${encodeURIComponent(value.value)}/edit`;
    picker.classList.toggle('has-value', value.value !== '');
    if (isMedia) {
      preview.hidden = !value.value;
      if (value.value) preview.src = `/admin/media/${encodeURIComponent(value.value)}/original`;
    }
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
    referenceDetails[option.id] = option;
    close();
    showSelection();
    value.dispatchEvent(new Event('change', { bubbles: true }));
  };
  uploadButton?.addEventListener('click', () => {
    document.dispatchEvent(new CustomEvent('seder:open-media-drawer', {
      detail: {
        type: picker.dataset.referenceType,
        folder: folderOf(picker.dataset.referenceFilter),
        onSelect: option => choose(option),
      },
    }));
  });
  createButton?.addEventListener('click', () => {
    const params = new URLSearchParams();
    if (picker.dataset.referenceFilter) params.set('filter', picker.dataset.referenceFilter);
    const query = params.toString() ? `?${params}` : '';
    document.dispatchEvent(new CustomEvent('seder:open-record-drawer', {
      detail: {
        title: `New ${picker.dataset.referenceType}`,
        url: `/admin/${encodeURIComponent(picker.dataset.referenceType)}/drawer/new${query}`,
        onSelect: option => choose(option),
      },
    }));
  });
  editButton?.addEventListener('click', () => {
    if (!value.value) return;
    document.dispatchEvent(new CustomEvent('seder:open-record-drawer', {
      detail: {
        title: `Edit ${label(value.value)}`,
        url: `/admin/records/${encodeURIComponent(value.value)}/drawer/edit`,
        onSelect: option => choose(option),
      },
    }));
  });
  const taken = () => {
    const group = picker.closest('[data-collection]');
    if (!group?.querySelector(':scope > [data-relation-state]')) return new Set();
    return new Set(Array.from(group.querySelectorAll('[data-reference-value]'))
      .filter(input => input !== value && input.value)
      .map(input => input.value));
  };
  const render = (message = 'No matching records') => {
    list.replaceChildren();
    search.removeAttribute('aria-activedescendant');
    if (!options.length) {
      const empty = document.createElement('li');
      empty.className = 'reference-empty';
      empty.textContent = message;
      list.append(empty);
    }
    options.forEach((option, index) => {
      const item = document.createElement('li');
      item.id = `${listId}-${index}`;
      item.setAttribute('role', 'option');
      item.setAttribute('aria-selected', 'false');
      if (option.thumbnail) {
        const thumb = document.createElement('img');
        thumb.className = 'reference-option-thumb';
        thumb.src = option.thumbnail;
        thumb.alt = '';
        thumb.loading = 'lazy';
        item.append(thumb);
      }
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
      const filter = picker.dataset.referenceFilter;
      const params = new URLSearchParams({ q: query });
      if (filter) params.set('filter', filter);
      const response = await fetch(`/admin/${encodeURIComponent(picker.dataset.referenceType)}/options?${params}`,
        { headers: { Accept: 'application/json' } });
      if (!response.ok) throw new Error(response.status);
      const exclude = taken();
      const found = (await response.json()).filter(option => !exclude.has(option.id));
      if (current !== request || document.activeElement !== search) return;
      options = found;
      render();
    } catch {
      if (current === request && document.activeElement === search) {
        options = [];
        render('Could not load records. Try again.');
      }
    }
  };

  search.addEventListener('focus', () => { search.select(); load(); });
  search.addEventListener('input', () => {
    clearTimeout(timer);
    request++;
    options = [];
    render('Searching…');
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
      clearTimeout(timer);
      request++;
      close();
      showSelection();
    }
  });
  search.addEventListener('blur', () => {
    clearTimeout(timer);
    request++;
    if (search.value.trim() === '' && value.value) {
      value.value = '';
      value.dispatchEvent(new Event('change', { bubbles: true }));
    }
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
  list.dispatchEvent(new Event('change', { bubbles: true }));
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

// Keep the saved publication state visible while edits are in progress.
const editorForm = document.querySelector('[data-editor-form]');
const publishPanel = document.querySelector('[data-publish-panel]');
if (editorForm && publishPanel) {
  const preview = document.querySelector('[data-editor-preview]');
  if (preview && document.getElementById(preview.dataset.openDialog)) preview.hidden = false;
  const dirtyStatus = publishPanel.querySelector('[data-editor-dirty]');
  const save = publishPanel.querySelector('[data-save-draft]');
  const publish = publishPanel.querySelector('[data-publish]');
  const scheduleTrigger = publishPanel.querySelector('[data-schedule-trigger]');
  const scheduleHelp = publishPanel.querySelector('[data-schedule-save-first]');
  const replaceSchedule = document.querySelector('[data-schedule-replace]');
  const allowCleanPublish = publish.hasAttribute('data-allow-clean-publish');
  let confirmed = false;
  replaceSchedule?.querySelector('[data-confirm-immediate]').addEventListener('click', () => {
    replaceSchedule.close();
    confirmed = true;
    editorForm.requestSubmit(publish);
    confirmed = false;
  });
  document.querySelector('[data-reopen-schedule]')?.showModal();
  const snapshot = () => JSON.stringify([...new FormData(editorForm)]);
  const savedForm = snapshot();
  const invalid = editorForm.hasAttribute('data-editor-invalid');
  const cleanPublished = publishPanel.dataset.status === 'published';
  let dirty = false;
  let submitting = false;
  const refresh = () => {
    dirty = invalid || snapshot() !== savedForm;
    const message = dirty ? 'Unsaved changes' : '';
    if (dirtyStatus.textContent !== message) dirtyStatus.textContent = message;
    save.disabled = cleanPublished && !dirty;
    publish.hidden = cleanPublished && !dirty && !allowCleanPublish;
    if (scheduleTrigger) {
      scheduleTrigger.disabled = dirty;
      scheduleHelp.hidden = !dirty;
    }
    document.querySelectorAll('[data-dirty-confirmation]').forEach(note => {
      note.hidden = !dirty;
    });
  };
  refresh();
  editorForm.addEventListener('input', refresh);
  editorForm.addEventListener('change', refresh);
  document.addEventListener('submit', event => {
    if (event.target !== editorForm && !event.target.matches('[data-publication-action]')) return;
    if (submitting) {
      event.preventDefault();
      return;
    }
    if (event.submitter === publish && replaceSchedule && !confirmed) {
      event.preventDefault();
      replaceSchedule.showModal();
      return;
    }
    submitting = true;
    if (event.target === editorForm) {
      dirtyStatus.textContent = event.submitter === publish ? 'Publishing…' : 'Saving draft…';
    }
  });
  window.addEventListener('pageshow', event => {
    if (!event.persisted) return;
    submitting = false;
    refresh();
  });
  window.addEventListener('beforeunload', event => {
    if (dirty && !submitting) event.preventDefault();
  });
  document.addEventListener('keydown', event => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey || document.querySelector('dialog[open]')) return;
    const key = event.key.toLowerCase();
    const submitter = key === 's' ? save : key === 'enter' ? publish : null;
    if (!submitter) return;
    event.preventDefault();
    if (submitting || submitter.disabled || submitter.hidden) return;
    editorForm.requestSubmit(submitter);
  });

  const notices = {
    saved: 'Draft saved',
    published: 'Published',
    unpublished: 'Unpublished. The draft is still available.',
    discarded: 'Draft restored to the published version.',
    'former-slug-removed': 'Former slug removed.',
    scheduled: 'Publication schedule saved.',
    'schedule-cancelled': 'Publication schedule cancelled.',
    uploaded: 'File uploaded and published.',
    'review-requested': 'Sent for review.',
    'review-approved': 'Approved. The current revision can now be published.',
    'review-rejected': 'Review rejected. Changes are needed before publication.',
    'review-failed': 'The review could not be changed. Reload to see its current state.',
  };
  const url = new URL(location.href);
  const notice = notices[url.searchParams.get('notice')];
  if (typeof notice === 'string') {
    document.querySelector('[data-editor-notice]').textContent = notice;
    url.searchParams.delete('notice');
    history.replaceState(null, '', url);
  }
}

const seoEditor = editorForm?.querySelector('[data-seo-editor]');
if (seoEditor) {
  const panel = seoEditor.closest('.form-section');
  const status = seoEditor.querySelector('[data-seo-preview-status]');
  const fields = [...seoEditor.querySelectorAll('[data-seo-input]')];
  let pending;
  let timer;

  const counters = () => {
    seoEditor.querySelectorAll('[data-seo-counter]').forEach(counter => {
      const field = fields.find(input => input.dataset.seoInput === counter.dataset.seoCounter);
      const effective = field.value.trim() || field.placeholder;
      counter.textContent = `${[...effective].length} / ${counter.dataset.guidance} characters`;
    });
  };

  const showPreview = ({ values, overridden_fields: overridden }) => {
    const empty = { title: 'No title yet', description: 'No description yet', canonical: 'Available after saving' };
    seoEditor.querySelectorAll('[data-seo-result]').forEach(line => {
      const key = line.dataset.seoResult;
      line.textContent = values[key] ?? empty[key];
    });
    fields.forEach(field => {
      const key = field.dataset.seoInput;
      const hint = seoEditor.querySelector(`[data-seo-inherited="${key}"]`);
      const inherited = !field.value.trim() && !overridden.includes(key) && values[key] !== undefined;
      const value = typeof values[key] === 'boolean' ? (values[key] ? 'Yes' : 'No') : values[key];
      hint.hidden = !inherited;
      hint.textContent = inherited && field.tagName === 'SELECT' ? `Inherited: ${value}` : 'Inherited';
      if (field.tagName !== 'SELECT') field.placeholder = inherited ? value : '';
    });
    counters();
  };

  const refreshSeo = () => {
    clearTimeout(timer);
    pending?.abort();
    if (panel.hidden) return;
    counters();
    timer = setTimeout(async () => {
      const controller = new AbortController();
      pending = controller;
      try {
        const response = await fetch(seoEditor.dataset.seoUrl, {
          method: 'POST',
          body: new URLSearchParams(new FormData(editorForm)),
          signal: controller.signal,
        });
        if (!response.ok) throw new Error('Preview request failed');
        const preview = await response.json();
        if (controller.signal.aborted) return;
        showPreview(preview);
        status.textContent = '';
      } catch {
        if (!controller.signal.aborted) status.textContent = 'Could not refresh the preview.';
      }
    }, 180);
  };
  editorForm.addEventListener('input', refreshSeo);
  editorForm.addEventListener('change', refreshSeo);
  new MutationObserver(refreshSeo).observe(panel, { attributes: true, attributeFilter: ['hidden'] });
  refreshSeo();
}

// Media library: upload as soon as a file is chosen (ADR 0049).
document.querySelectorAll('[data-media-file]').forEach(input => {
  input.addEventListener('change', () => {
    if (input.files.length) input.form.requestSubmit();
  });
});

// Media focal point & non-destructive crop box (ADR 0049, ADR 0080).
document.querySelectorAll('[data-focal-picker]').forEach(picker => {
  const form = document.querySelector('[data-editor-form]');
  const focalInputs = ['focal_x', 'focal_y'].map(name => form?.querySelector(`[name="${name}"]`));
  const cropInputs = ['crop_x', 'crop_y', 'crop_w', 'crop_h'].map(name => form?.querySelector(`[name="${name}"]`));
  const marker = picker.querySelector('[data-focal-marker]');
  const cropRect = picker.querySelector('[data-crop-rect]');
  const section = picker.closest('.media-preview');
  const modeButtons = section ? [...section.querySelectorAll('[data-media-mode]')] : [];
  const resetBtn = section?.querySelector('[data-crop-reset]');
  if (focalInputs.some(input => !input)) return;

  const clamp01 = value => Math.min(1, Math.max(0, value));
  const notify = list => list.forEach(input => input && input.dispatchEvent(new Event('input', { bubbles: true })));

  const placeFocal = () => {
    const [x, y] = focalInputs.map(input => input.value === '' ? 0.5 : Number(input.value));
    marker.style.left = `${x * 100}%`;
    marker.style.top = `${y * 100}%`;
  };

  const placeCrop = () => {
    if (!cropRect || cropInputs.some(input => !input)) return;
    if (cropInputs.some(input => input.value === '')) {
      cropRect.hidden = true;
      return;
    }
    const [x, y, w, h] = cropInputs.map(input => clamp01(Number(input.value)));
    if (w < 0.01 || h < 0.01) {
      cropRect.hidden = true;
      return;
    }
    cropRect.hidden = false;
    cropRect.style.left = `${x * 100}%`;
    cropRect.style.top = `${y * 100}%`;
    cropRect.style.width = `${w * 100}%`;
    cropRect.style.height = `${h * 100}%`;
  };

  const setMode = mode => {
    picker.dataset.mode = mode;
    modeButtons.forEach(btn => btn.setAttribute('aria-pressed', String(btn.dataset.mediaMode === mode)));
  };
  modeButtons.forEach(btn => btn.addEventListener('click', () => setMode(btn.dataset.mediaMode)));

  if (resetBtn && cropInputs.every(Boolean)) {
    resetBtn.addEventListener('click', () => {
      cropInputs.forEach(input => { input.value = ''; });
      notify(cropInputs);
      placeCrop();
    });
  }

  let dragStart = null;
  picker.addEventListener('pointerdown', event => {
    if (picker.dataset.mode !== 'crop' || cropInputs.some(input => !input)) return;
    const box = picker.querySelector('img').getBoundingClientRect();
    dragStart = {
      x: clamp01((event.clientX - box.left) / box.width),
      y: clamp01((event.clientY - box.top) / box.height),
      box,
    };
    picker.setPointerCapture?.(event.pointerId);
  });

  picker.addEventListener('pointermove', event => {
    if (!dragStart) return;
    const curX = clamp01((event.clientX - dragStart.box.left) / dragStart.box.width);
    const curY = clamp01((event.clientY - dragStart.box.top) / dragStart.box.height);
    const x = Math.min(dragStart.x, curX);
    const y = Math.min(dragStart.y, curY);
    const w = Math.abs(curX - dragStart.x);
    const h = Math.abs(curY - dragStart.y);
    if (w >= 0.01 && h >= 0.01) {
      cropInputs[0].value = x.toFixed(3);
      cropInputs[1].value = y.toFixed(3);
      cropInputs[2].value = w.toFixed(3);
      cropInputs[3].value = h.toFixed(3);
      placeCrop();
    }
  });

  picker.addEventListener('pointerup', () => {
    if (!dragStart) return;
    dragStart = null;
    notify(cropInputs);
  });

  picker.addEventListener('click', event => {
    if (picker.dataset.mode === 'crop') return;
    const box = picker.querySelector('img').getBoundingClientRect();
    focalInputs[0].value = clamp01((event.clientX - box.left) / box.width).toFixed(3);
    focalInputs[1].value = clamp01((event.clientY - box.top) / box.height).toFixed(3);
    notify(focalInputs);
    placeFocal();
  });

  focalInputs.forEach(input => input.addEventListener('input', placeFocal));
  cropInputs.forEach(input => input && input.addEventListener('input', placeCrop));
});

// Video fields: paste a link, see the provider's title and thumbnail, add a
// caption (ADR 0056). The textarea keeps the stored JSON or a bare link.
function enhanceVideo(root) {
  if (root.dataset.videoReady !== undefined) return;
  const store = root.querySelector('textarea');
  const label = root.querySelector('.field-label');
  let value = null;
  let link = store.value.trim();
  if (link.startsWith('{')) {
    try { value = JSON.parse(link); link = value.url ?? ''; } catch { return; }
  }
  root.dataset.videoReady = '';
  const id = store.id;
  store.id = `${id}-json`;
  label.htmlFor = id;
  const input = Object.assign(document.createElement('input'), {
    type: 'url', id, value: link, placeholder: store.placeholder, autocomplete: 'off',
  });
  copyFieldFeedback(store, input);
  const status = Object.assign(document.createElement('p'), { className: 'field-note video-field__status' });
  status.setAttribute('aria-live', 'polite');
  const card = Object.assign(document.createElement('div'), { className: 'video-card' });
  const captionLabel = Object.assign(document.createElement('label'), { className: 'field video-field__caption' });
  captionLabel.innerHTML = '<span class="field-label">Caption</span>';
  const caption = Object.assign(document.createElement('input'), { type: 'text', maxLength: 500, value: value?.caption ?? '' });
  captionLabel.append(caption);
  root.querySelector('[data-video-fallback]')?.remove();
  store.hidden = true;
  store.after(input, status, card, captionLabel);

  const write = () => {
    if (value) {
      const text = caption.value.trim();
      if (text) value.caption = text; else delete value.caption;
      store.value = JSON.stringify(value);
    } else {
      store.value = input.value.trim();
    }
    store.dispatchEvent(new Event('input', { bubbles: true }));
  };
  const show = () => {
    card.replaceChildren();
    card.hidden = !value;
    captionLabel.hidden = !value;
    if (!value) return;
    if (value.thumbnail) {
      card.append(Object.assign(document.createElement('img'), { src: value.thumbnail, alt: '', loading: 'lazy' }));
    }
    const text = document.createElement('div');
    text.append(Object.assign(document.createElement('strong'), { textContent: value.title || 'Untitled video' }));
    const provider = { youtube: 'YouTube', vimeo: 'Vimeo', dailymotion: 'Dailymotion' }[value.provider];
    text.append(Object.assign(document.createElement('span'), {
      textContent: [value.author, provider].filter(Boolean).join(' · '),
    }));
    card.append(text);
  };
  let request = 0;
  const look = async () => {
    const current = ++request;
    const pasted = input.value.trim();
    if (!pasted) { value = null; status.textContent = ''; show(); write(); return; }
    if (value && pasted === value.url) return;
    status.textContent = 'Looking up the video…';
    let reply = null;
    let ok = false;
    try {
      const response = await fetch(`/admin/video-lookup?url=${encodeURIComponent(pasted)}`, { headers: { Accept: 'application/json' } });
      ok = response.ok;
      reply = await response.json();
    } catch {}
    if (current !== request) return;
    if (ok) {
      value = reply;
      status.textContent = '';
    } else {
      value = reply?.value ?? null;
      status.textContent = reply?.error ?? 'The video could not be looked up.';
    }
    if (value && caption.value.trim()) value.caption = caption.value.trim();
    show();
    write();
  };
  let timer;
  input.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(look, 400); });
  input.addEventListener('change', () => { clearTimeout(timer); look(); });
  caption.addEventListener('input', write);
  show();
}

document.querySelectorAll('[data-video-field]').forEach(enhanceVideo);
new MutationObserver(records => {
  for (const record of records) {
    for (const node of record.addedNodes) {
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      if (node.matches('[data-video-field]')) enhanceVideo(node);
      node.querySelectorAll('[data-video-field]').forEach(enhanceVideo);
    }
  }
}).observe(document.body, { childList: true, subtree: true });

// Inline media upload and picker drawer (ADR 0067).
const mediaDrawer = document.querySelector('[data-media-drawer]');
if (mediaDrawer) {
  const fileInput = mediaDrawer.querySelector('[data-media-drawer-file]');
  const errorBox = mediaDrawer.querySelector('[data-media-drawer-error]');
  const errorText = mediaDrawer.querySelector('[data-media-drawer-error-text]');
  const statusNote = mediaDrawer.querySelector('[data-media-drawer-status]');
  const searchInput = mediaDrawer.querySelector('[data-media-drawer-search]');
  const results = mediaDrawer.querySelector('[data-media-drawer-results]');
  let currentType = 'media';
  let currentFolder = '';
  let onSelect = null;
  let searchSeq = 0;
  let searchTimer;

  const setError = message => {
    errorBox.hidden = !message;
    errorText.textContent = message || '';
  };

  const loadLibrary = async () => {
    const seq = ++searchSeq;
    const params = new URLSearchParams({ q: searchInput.value.trim() });
    try {
      const response = await fetch(`/admin/${encodeURIComponent(currentType)}/options?${params}`, {
        headers: { Accept: 'application/json' },
      });
      if (!response.ok) throw new Error(response.status);
      const items = await response.json();
      if (seq !== searchSeq) return;
      results.replaceChildren(...items.map(option => {
        const card = document.createElement('button');
        card.type = 'button';
        card.className = 'media-drawer__item';
        if (option.thumbnail) {
          const img = document.createElement('img');
          img.src = option.thumbnail;
          img.alt = '';
          img.loading = 'lazy';
          card.append(img);
        }
        const label = document.createElement('span');
        label.textContent = option.label;
        card.append(label);
        card.addEventListener('click', () => {
          referenceLabels[option.id] = option.label;
          mediaDrawer.close();
          onSelect?.(option);
        });
        return card;
      }));
      if (!items.length) {
        const empty = document.createElement('p');
        empty.className = 'field-note';
        empty.textContent = 'No matching media yet. Upload a file above.';
        results.append(empty);
      }
    } catch {
      if (seq === searchSeq) results.textContent = 'Could not load media library.';
    }
  };

  searchInput.addEventListener('input', () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(loadLibrary, 150);
  });

  fileInput.addEventListener('change', async () => {
    const file = fileInput.files?.[0];
    if (!file) return;
    const csrf = document.querySelector('form input[name="csrf_token"]')?.value || '';
    const form = new FormData();
    form.append('csrf_token', csrf);
    if (currentType === 'media:image') form.append('kind', 'image');
    if (currentFolder) form.append('folder', currentFolder);
    form.append('file', file);
    setError('');
    statusNote.textContent = 'Uploading…';
    try {
      const response = await fetch('/admin/media/upload', {
        method: 'POST',
        headers: { Accept: 'application/json' },
        body: form,
      });
      const payload = await response.json().catch(() => ({}));
      if (!response.ok) {
        setError(payload.error || 'Upload failed.');
        statusNote.textContent = '';
        return;
      }
      statusNote.textContent = '';
      referenceLabels[payload.id] = payload.label;
      mediaDrawer.close();
      onSelect?.(payload);
    } catch {
      setError('Could not upload the file.');
      statusNote.textContent = '';
    } finally {
      fileInput.value = '';
    }
  });

  document.addEventListener('seder:open-media-drawer', event => {
    currentType = event.detail?.type || 'media';
    currentFolder = event.detail?.folder || '';
    onSelect = event.detail?.onSelect || null;
    const accepted = /^media:accept:(.+)$/.exec(currentType || '');
    fileInput.accept = accepted
      ? accepted[1].split(',').map(extension => `.${extension}`).join(',')
      : currentType === 'media:image'
        ? 'image/jpeg,image/png,image/gif,image/webp,image/avif,image/svg+xml'
        : 'image/jpeg,image/png,image/gif,image/webp,image/avif,image/svg+xml,application/pdf';
    searchInput.value = '';
    setError('');
    statusNote.textContent = '';
    mediaDrawer.showModal();
    loadLibrary();
  });
}

// Slide-over drawer for creating and quick-editing related records (ADR 0068).
const recordDrawer = document.querySelector('[data-record-drawer]');
if (recordDrawer) {
  const heading = recordDrawer.querySelector('#record-drawer-title');
  const content = recordDrawer.querySelector('[data-record-drawer-content]');
  let onRecordSaved = null;

  const wireDrawerForm = () => {
    content.querySelectorAll('[data-reference-picker]').forEach(enhanceReference);
    const form = content.querySelector('[data-drawer-form]');
    if (!form) return;
    form.addEventListener('submit', async event => {
      event.preventDefault();
      // Renumber any repeatable collections inside the drawer before serialising.
      Array.from(form.querySelectorAll('[data-collection]')).reverse().forEach(group => {
        const prefix = group.dataset.fieldName;
        group.querySelectorAll(':scope > [data-collection-items] > [data-collection-item]').forEach((row, index) => {
          const oldIndex = row.dataset.collectionIndex;
          renameOrderedInputs(row, `${prefix}.${oldIndex}.`, `${prefix}.${index}.`);
          row.dataset.collectionIndex = index;
        });
      });
      const formData = new FormData(form);
      if (event.submitter?.name) formData.set(event.submitter.name, event.submitter.value);
      const body = new URLSearchParams();
      for (const [key, value] of formData.entries()) body.append(key, String(value));
      try {
        const response = await fetch(form.action, {
          method: 'POST',
          headers: {
            Accept: 'application/json',
            'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8',
          },
          body,
        });
        if (response.ok) {
          const saved = await response.json();
          referenceLabels[saved.id] = saved.label;
          recordDrawer.close();
          onRecordSaved?.(saved);
          return;
        }
        if (response.status === 422) {
          content.innerHTML = await response.text();
          wireDrawerForm();
          return;
        }
        content.innerHTML = '<div class="alert" role="alert"><p>Could not save the related record.</p></div>';
      } catch {
        content.innerHTML = '<div class="alert" role="alert"><p>Could not save the related record.</p></div>';
      }
    });
  };

  document.addEventListener('seder:open-record-drawer', async event => {
    const { title, url, onSelect } = event.detail || {};
    if (!url) return;
    onRecordSaved = onSelect || null;
    heading.textContent = title || 'Related record';
    content.innerHTML = '<p class="field-note">Loading…</p>';
    recordDrawer.showModal();
    try {
      const response = await fetch(url, { headers: { Accept: 'text/html' } });
      if (!response.ok) throw new Error(response.status);
      content.innerHTML = await response.text();
      wireDrawerForm();
      content.querySelector('input:not([type="hidden"]), textarea, select')?.focus();
    } catch {
      content.innerHTML = '<div class="alert" role="alert"><p>Could not load the form.</p></div>';
    }
  });
}

for (const fieldset of document.querySelectorAll('[data-location-field]')) {
  const queryInput = fieldset.querySelector('[data-location-query]');
  const searchBtn = fieldset.querySelector('[data-location-search]');
  const reverseBtn = fieldset.querySelector('[data-location-reverse]');
  const statusEl = fieldset.querySelector('[data-location-status]');
  const resultsEl = fieldset.querySelector('[data-location-results]');
  const latInput = fieldset.querySelector('[data-location-lat]');
  const lngInput = fieldset.querySelector('[data-location-lng]');
  const labelInput = fieldset.querySelector('[data-location-label]');
  const addressInput = fieldset.querySelector('[data-location-address]');
  const mapUrlInput = fieldset.querySelector('[data-location-map-url]');

  const renderResults = items => {
    if (!resultsEl) return;
    resultsEl.innerHTML = '';
    if (!items || !items.length) {
      if (statusEl) statusEl.textContent = 'No matching locations found.';
      return;
    }
    if (statusEl) statusEl.textContent = `Found ${items.length} result${items.length === 1 ? '' : 's'}. Select one to fill the fields.`;
    for (const item of items) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'location-field__result';
      const title = document.createElement('strong');
      title.textContent = item.label || `${item.lat}, ${item.lng}`;
      const sub = document.createElement('small');
      sub.textContent = item.address || `${item.lat}, ${item.lng}`;
      btn.append(title, sub);
      btn.addEventListener('click', () => {
        if (latInput) latInput.value = item.lat ?? '';
        if (lngInput) lngInput.value = item.lng ?? '';
        if (labelInput && item.label) labelInput.value = item.label;
        if (addressInput && item.address) addressInput.value = item.address;
        if (mapUrlInput && item.map_url) mapUrlInput.value = item.map_url;
        resultsEl.innerHTML = '';
        if (statusEl) statusEl.textContent = 'Location updated.';
      });
      resultsEl.append(btn);
    }
  };

  const runGeocode = async url => {
    if (statusEl) statusEl.textContent = 'Searching…';
    if (resultsEl) resultsEl.innerHTML = '';
    try {
      const response = await fetch(url, { headers: { Accept: 'application/json' } });
      const payload = await response.json();
      if (!response.ok) {
        if (statusEl) statusEl.textContent = payload.error || 'Geocoding failed.';
        return;
      }
      renderResults(payload.results || []);
    } catch {
      if (statusEl) statusEl.textContent = 'Could not reach the geocoding service.';
    }
  };

  searchBtn?.addEventListener('click', () => {
    const q = queryInput?.value?.trim();
    if (!q) {
      if (statusEl) statusEl.textContent = 'Enter an address or place name to search.';
      return;
    }
    runGeocode(`/admin/location-geocode?q=${encodeURIComponent(q)}`);
  });

  reverseBtn?.addEventListener('click', () => {
    const lat = latInput?.value?.trim();
    const lng = lngInput?.value?.trim();
    if (!lat || !lng) {
      if (statusEl) statusEl.textContent = 'Enter latitude and longitude first.';
      return;
    }
    runGeocode(`/admin/location-geocode?lat=${encodeURIComponent(lat)}&lng=${encodeURIComponent(lng)}`);
  });
}

for (const form of document.querySelectorAll('form[data-confirm]')) {
  form.addEventListener('submit', event => {
    const message = form.getAttribute('data-confirm');
    if (message && !window.confirm(message)) {
      event.preventDefault();
    }
  });
}

// BYOK AI editorial assistant: populate unsaved editor fields from a prompt (ADR 0081).
for (const aiForm of document.querySelectorAll('[data-ai-draft-form]')) {
  const endpoint = aiForm.getAttribute('data-ai-endpoint');
  const statusEl = aiForm.querySelector('[data-ai-draft-status]');
  const submitBtn = aiForm.querySelector('[data-ai-draft-submit]');
  const dialog = aiForm.closest('dialog');
  const editorForm = document.querySelector('[data-editor-form]');
  const editorNotice = document.querySelector('[data-editor-notice]');

  aiForm.addEventListener('submit', async event => {
    event.preventDefault();
    if (!endpoint || !editorForm) return;
    const prompt = aiForm.querySelector('[name="prompt"]')?.value?.trim() || '';
    const csrf_token = aiForm.querySelector('[name="csrf_token"]')?.value || '';
    if (!prompt) return;

    if (submitBtn) submitBtn.disabled = true;
    if (statusEl) statusEl.innerHTML = '<p class="field-note">Generating draft…</p>';
    try {
      const response = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: JSON.stringify({ csrf_token, prompt }),
      });
      const payload = await response.json().catch(() => ({}));
      if (!response.ok) {
        const msg = payload.error || 'Could not generate AI draft.';
        if (statusEl) statusEl.innerHTML = `<div class="alert" role="alert"><p>${msg}</p></div>`;
        return;
      }
      const fields = payload.fields || {};
      let populated = 0;
      for (const [key, value] of Object.entries(fields)) {
        const control = editorForm.querySelector(`[name="${CSS.escape(key)}"]`);
        if (!control) continue;
        if (control.type === 'checkbox') {
          control.checked = Boolean(value);
        } else if (typeof value === 'object' && value !== null) {
          control.value = JSON.stringify(value);
        } else {
          control.value = String(value);
        }
        control.dispatchEvent(new Event('input', { bubbles: true }));
        control.dispatchEvent(new Event('change', { bubbles: true }));
        populated += 1;
      }
      if (editorNotice) {
        editorNotice.innerHTML = `<div class="notice" role="status"><p>AI draft populated ${populated} field(s) — review and save when ready.</p></div>`;
      }
      if (statusEl) statusEl.innerHTML = '';
      dialog?.close();
    } catch {
      if (statusEl) statusEl.innerHTML = '<div class="alert" role="alert"><p>Network error contacting AI assistant.</p></div>';
    } finally {
      if (submitBtn) submitBtn.disabled = false;
    }
  });
}

// Edits a menu as a tree with a form for the selected item (ADR 0104). The textarea keeps the
// stored value and stays the editor when the value is not a menu.
const MENU_ITEM_LIMIT = 200;
const isMenu = items => Array.isArray(items) && items.every(item => item && typeof item === 'object'
  && !Array.isArray(item) && (item.children === undefined || isMenu(item.children)));

function enhanceMenu(root) {
  if (root.dataset.ready !== undefined) return;
  root.dataset.ready = '';
  const part = name => root.querySelector(`[data-menu-${name}]`);
  const make = (tag, properties = {}, ...children) => {
    const node = Object.assign(document.createElement(tag), properties);
    node.append(...children);
    return node;
  };
  const value = part('value');
  let items;
  try { items = JSON.parse(value.value || '[]'); } catch { return; }
  if (!isMenu(items)) return;

  const types = {};
  let locales = [];
  for (const script of document.querySelectorAll('[data-record-cards]')) {
    const page = JSON.parse(script.textContent);
    Object.assign(types, page.types);
    for (const [id, record] of Object.entries(page.records)) referenceDetails[id] ??= record;
    locales = page.locales ?? locales;
  }
  // The default language comes first; a site without languages has one nameless entry.
  const codes = locales.length ? locales.map(({ code }) => code) : [''];
  const maxDepth = Number(root.dataset.menuDepth);
  const [form, tree, kind, type, url, newTab, scope, status] = ['form', 'tree', 'kind', 'type', 'url', 'new-tab', 'scope', 'status'].map(part);
  const preview = part('preview');
  const language = preview.querySelector('select');
  const actions = Object.fromEntries([...root.querySelectorAll('[data-menu-action]')].map(button => [button.dataset.menuAction, button]));

  const locate = (wanted, list = items, parent = null, depth = 1) => {
    for (const [index, item] of list.entries()) {
      if (item === wanted) return { list, index, parent, depth };
      const found = locate(wanted, item.children ?? [], item, depth + 1);
      if (found) return found;
    }
    return null;
  };
  const height = item => 1 + Math.max(0, ...(item.children ?? []).map(height));
  const count = list => list.reduce((sum, item) => sum + 1 + count(item.children ?? []), 0);
  const ownLabel = (label, code) => {
    if (typeof label === 'string') return label;
    const { fallbacks = [] } = locales.find(entry => entry.code === code) ?? {};
    return [code, ...fallbacks].map(entry => label?.[entry]).find(Boolean);
  };
  const recordLabel = ({ record }) => record?.id
    && (referenceLabels[record.id] ?? referenceDetails[record.id]?.label);
  const labelOf = item => ownLabel(item.label, language.value || codes[0]) || recordLabel(item) || 'Untitled';

  // Items the server refused, found by their path in the refused value.
  const broken = new Set();
  const errors = JSON.parse(root.dataset.menuErrors);
  const markBroken = (list, path) => list.forEach((item, index) => {
    const own = `${path}[${index}]`;
    const below = `${own}.children`;
    if (errors.some(error => error === own || (error.startsWith(`${own}.`) && !error.startsWith(below)))) broken.add(item);
    markBroken(item.children ?? [], below);
  });
  markBroken(items, root.dataset.menuName);
  let selected = [...broken][0] ?? items[0] ?? null;

  const noteOf = item => {
    const { record } = item;
    const notes = [record ? types[record.type] ?? record.type : item.url ?? 'Heading'];
    if (record && !record.id) notes.push('No record chosen');
    else if (record && !recordLabel(item)) notes.push('Unavailable');
    else if (record && referenceDetails[record.id]?.unpublished) notes.push('Not published');
    if (item.locales?.only) notes.push(`Only ${item.locales.only.join(', ')}`);
    if (item.locales?.except) notes.push(`Not ${item.locales.except.join(', ')}`);
    if (broken.has(item)) notes.push('Needs a correction');
    return notes.join(' · ');
  };
  const isHidden = ({ locales: rule }) => {
    const code = language.value;
    return Boolean(code && rule && (rule.only ? !rule.only.includes(code) : rule.except?.includes(code)));
  };
  const renderList = (list, hiddenAbove) => make('ul', { className: 'menu-tree' }, ...list.map(item => {
    const hidden = hiddenAbove || isHidden(item);
    const button = make('button', { type: 'button', className: 'menu-tree__item' },
      make('span', { textContent: labelOf(item) }), make('small', { textContent: noteOf(item) }));
    button.classList.toggle('is-hidden', hidden);
    button.classList.toggle('is-broken', broken.has(item));
    if (hidden) button.append(make('small', { textContent: `Hidden in ${language.value}` }));
    if (item === selected) button.setAttribute('aria-current', 'true');
    button.addEventListener('click', () => { select(item); focusItem(); });
    button.addEventListener('keydown', event => {
      const move = { ArrowUp: 'up', ArrowDown: 'down', ArrowRight: 'in', ArrowLeft: 'out' }[event.key];
      if (!event.altKey || !move) return;
      event.preventDefault();
      if (item !== selected) select(item);
      if (!actions[move].disabled) actions[move].click();
      focusItem();
    });
    return make('li', {}, button, ...(item.children?.length ? [renderList(item.children, hidden)] : []));
  }));
  const focusItem = () => tree.querySelector('[aria-current]')?.focus();

  const renderTree = () => {
    tree.replaceChildren(items.length ? renderList(items, false)
      : make('p', { className: 'field-note', textContent: 'This menu has no items.' }));
    const full = count(items) >= MENU_ITEM_LIMIT;
    actions.add.disabled = full;
    const place = selected && locate(selected);
    if (!place) return;
    const below = count(selected.children ?? []);
    actions.up.disabled = place.index === 0;
    actions.down.disabled = place.index === place.list.length - 1;
    actions.in.disabled = place.index === 0 || place.depth + height(selected) > maxDepth;
    actions.out.disabled = !place.parent;
    actions.inside.disabled = full || place.depth >= maxDepth;
    actions.remove.textContent = below ? `Remove with ${below} below` : 'Remove';
  };
  const store = () => {
    value.value = items.length ? JSON.stringify(items) : '';
    renderTree();
    value.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const edited = () => { broken.delete(selected); store(); };

  const labels = codes.map(code => {
    const input = make('input', { type: 'text', className: 'ui-input', maxLength: 200 });
    part('labels').append(make('label', { className: 'field' },
      make('span', { className: 'field-label', textContent: code ? `Label (${code})` : 'Label' }), input));
    input.addEventListener('input', () => {
      const texts = Object.fromEntries(labels.filter(entry => entry.input.value.trim()).map(entry => [entry.code, entry.input.value]));
      const written = Object.keys(texts);
      // A text for the default language alone serves every language.
      if (!written.length) delete selected.label;
      else selected.label = written.length === 1 && written[0] === codes[0] ? texts[codes[0]] : texts;
      hintLabels();
      edited();
    });
    return { code, input };
  });
  // An empty label shows what the visitor will see instead.
  const hintLabels = () => {
    for (const { code, input } of labels) {
      input.placeholder = (code !== codes[0] && ownLabel(selected.label, code)) || recordLabel(selected) || '';
    }
  };
  const boxes = locales.map(({ code }) => {
    const box = make('input', { type: 'checkbox', value: code });
    part('codes').append(make('label', { className: 'ui-choice' }, box, ` ${code}`));
    box.addEventListener('change', () => storeLocales());
    return box;
  });
  const storeLocales = () => {
    part('codes').hidden = !scope.value;
    if (scope.value) selected.locales = { [scope.value]: boxes.filter(box => box.checked).map(box => box.value) };
    else delete selected.locales;
    edited();
  };

  const showPicker = () => {
    const input = make('input', { type: 'text', id: `${root.dataset.menuName}-record`, value: selected.record.id });
    input.dataset.referenceValue = '';
    const picker = make('span', { className: 'reference-picker' }, input);
    picker.dataset.referencePicker = '';
    picker.dataset.referenceType = type.value;
    part('record').replaceChildren(picker);
    enhanceReference(picker);
    input.addEventListener('change', () => {
      selected.record = { type: type.value, id: input.value };
      hintLabels();
      edited();
    });
  };
  const showLink = () => {
    const current = selected.record ? 'record' : selected.url === undefined ? 'heading' : 'url';
    kind.value = current;
    for (const row of root.querySelectorAll('[data-menu-for]')) row.hidden = row.dataset.menuFor !== current;
    part('link').hidden = current === 'heading';
    newTab.checked = selected.new_tab === true;
    url.value = selected.url ?? '';
    if (current === 'record') {
      type.value = selected.record.type;
      showPicker();
    } else {
      part('record').replaceChildren();
    }
    hintLabels();
  };
  const select = item => {
    selected = item;
    form.hidden = !item;
    if (item) {
      for (const { code, input } of labels) {
        input.value = (typeof item.label === 'string' ? code === codes[0] && item.label : item.label?.[code]) || '';
      }
      scope.value = ['only', 'except'].find(rule => item.locales?.[rule]) ?? '';
      part('codes').hidden = !scope.value;
      for (const box of boxes) box.checked = Boolean(item.locales?.[scope.value]?.includes(box.value));
      showLink();
    }
    renderTree();
  };

  const newItem = () => (type.options.length ? { record: { type: type.options[0].value, id: '' } } : { url: '' });
  const run = {
    add() { items.push(newItem()); select(items.at(-1)); kind.focus(); },
    inside() {
      (selected.children ??= []).push(newItem());
      select(selected.children.at(-1));
      kind.focus();
    },
    up({ list, index }) { list.splice(index - 1, 0, ...list.splice(index, 1)); },
    down({ list, index }) { list.splice(index + 1, 0, ...list.splice(index, 1)); },
    in({ list, index }) {
      const [item] = list.splice(index, 1);
      (list[index - 1].children ??= []).push(item);
    },
    out({ list, index, parent }) {
      const [item] = list.splice(index, 1);
      if (!list.length) delete parent.children;
      const above = locate(parent);
      above.list.splice(above.index + 1, 0, item);
    },
    remove({ list, index, parent }) {
      list.splice(index, 1);
      if (parent && !list.length) delete parent.children;
      select(list[index] ?? list[index - 1] ?? parent);
      (selected ? tree.querySelector('[aria-current]') : actions.add).focus();
    },
  };
  for (const [name, button] of Object.entries(actions)) {
    button.addEventListener('click', () => {
      run[name](selected && locate(selected));
      store();
      if (name === 'remove') { status.textContent = 'Item removed.'; if (selected) focusItem(); return; }
      const { list, index, depth } = locate(selected);
      status.textContent = `${labelOf(selected)}: item ${index + 1} of ${list.length} on level ${depth}.`;
      // A button that has just become unavailable would lose the focus.
      if (button.disabled) focusItem();
    });
  }
  kind.addEventListener('change', () => {
    delete selected.record;
    delete selected.url;
    if (kind.value === 'record') selected.record = { type: type.value || type.options[0].value, id: '' };
    else if (kind.value === 'url') selected.url = '';
    else delete selected.new_tab;
    showLink();
    edited();
  });
  type.addEventListener('change', () => {
    selected.record = { type: type.value, id: '' };
    showLink();
    edited();
  });
  url.addEventListener('input', () => { selected.url = url.value.trim(); edited(); });
  newTab.addEventListener('change', () => {
    if (newTab.checked) selected.new_tab = true;
    else delete selected.new_tab;
    edited();
  });
  scope.addEventListener('change', storeLocales);
  language.addEventListener('change', renderTree);

  for (const option of type.options) option.textContent = types[option.value] ?? option.value;
  language.append(...locales.map(({ code }) => make('option', { value: code, textContent: code })));
  preview.hidden = part('languages').hidden = locales.length < 2;
  value.hidden = true;
  part('ui').hidden = false;
  select(selected);
}
document.querySelectorAll('[data-menu-editor]').forEach(enhanceMenu);
new MutationObserver(records => {
  for (const { addedNodes } of records) {
    for (const node of addedNodes) {
      if (node.nodeType === Node.ELEMENT_NODE) node.querySelectorAll('[data-menu-editor]').forEach(enhanceMenu);
    }
  }
}).observe(document.body, { childList: true, subtree: true });
