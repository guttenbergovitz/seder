function selectTab(tab) {
  const group = tab.closest('[data-tabs]');
  for (const item of group.querySelectorAll('[role=tab]')) {
    item.setAttribute('aria-selected', String(item === tab));
    item.tabIndex = item === tab ? 0 : -1;
    document.getElementById(item.getAttribute('aria-controls')).hidden = item !== tab;
  }
}

document.querySelectorAll('[data-editor-tabs]').forEach(group => {
  const tablist = group.querySelector('[role=tablist]');
  const tabs = [...tablist.querySelectorAll('[role=tab]')];
  for (const tab of tabs) {
    const panel = document.getElementById(tab.getAttribute('aria-controls'));
    panel.setAttribute('role', 'tabpanel');
    panel.setAttribute('aria-labelledby', tab.id);
  }
  group.dataset.tabsReady = '';
  tablist.hidden = false;
  selectTab(tabs.find(tab => tab.getAttribute('aria-selected') === 'true'));

  const form = group.closest('form');
  form.addEventListener('invalid', event => {
    // Native validation checks every tab. Reveal the first invalid control
    // before the browser tries to focus it.
    const first = Array.from(form.elements).find(control => control.willValidate && !control.validity.valid);
    if (event.target !== first) return;
    const panel = first.closest('[role=tabpanel]');
    const tab = tabs.find(item => item.getAttribute('aria-controls') === panel?.id);
    if (tab) selectTab(tab);
  }, true);
});

// Reveal any collapsed `<details>` section when a nested form control fails native validation.
document.addEventListener('invalid', event => {
  let node = event.target?.closest?.('details');
  while (node) {
    node.open = true;
    node = node.parentElement?.closest?.('details');
  }
}, true);

document.addEventListener('keydown', event => {
  const tab = event.target.closest('[role=tab]');
  if (!tab || !['ArrowRight', 'ArrowLeft', 'Home', 'End'].includes(event.key)) return;
  event.preventDefault();
  const tabs = [...tab.closest('[role=tablist]').querySelectorAll('[role=tab]')];
  const offset = event.key === 'ArrowRight' ? 1 : -1;
  const next = event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs.at(-1)
    : tabs[(tabs.indexOf(tab) + offset + tabs.length) % tabs.length];
  selectTab(next);
  next.focus();
});
document.addEventListener('click', event => {
  const trigger = event.target.closest('button');
  if (!trigger) return;
  if (trigger.matches('[data-open-dialog]')) {
    document.getElementById(trigger.dataset.openDialog).showModal();
  } else if (trigger.matches('[data-close-dialog]')) {
    trigger.closest('dialog').close();
  } else if (trigger.matches('[data-toast], [data-dismiss-toast]')) {
    trigger.closest('[data-notice]').querySelector('.ui-toast').hidden = trigger.matches('[data-dismiss-toast]');
    if (trigger.matches('[data-dismiss-toast]')) trigger.closest('[data-notice]').querySelector('[data-toast]').focus();
  } else if (trigger.matches('[role=tab]')) {
    selectTab(trigger);
  } else if (trigger.matches('[data-copy-value]')) {
    const value = trigger.dataset.copyValue || '';
    const original = trigger.dataset.copyLabel || trigger.textContent;
    trigger.dataset.copyLabel = original;
    navigator.clipboard?.writeText(value).then(() => {
      trigger.textContent = 'Copied';
      clearTimeout(Number(trigger.dataset.copyTimer || 0));
      trigger.dataset.copyTimer = String(setTimeout(() => {
        trigger.textContent = original;
      }, 2000));
    }).catch(() => {});
  } else if (trigger.matches('[data-page]')) {
    const pagination = trigger.closest('.ui-pagination');
    for (const item of pagination.querySelectorAll('[data-page]')) {
      if (item === trigger) item.setAttribute('aria-current', 'page');
      else item.removeAttribute('aria-current');
    }
    pagination.querySelector('output').value = 'Page ' + trigger.dataset.page + ' of ' +
      pagination.querySelectorAll('[data-page]').length;
  }
});

// Shared drag-and-drop file upload zone (`[data-dropzone]`).
document.querySelectorAll('[data-dropzone]').forEach(zone => {
  const input = zone.querySelector('input[type="file"]');
  const form = zone.closest('form');
  if (!input || !form) return;
  const prevent = event => {
    event.preventDefault();
    event.stopPropagation();
  };
  ['dragenter', 'dragover'].forEach(name => {
    zone.addEventListener(name, event => {
      prevent(event);
      zone.classList.add('is-dragover');
    });
  });
  ['dragleave', 'drop'].forEach(name => {
    zone.addEventListener(name, event => {
      prevent(event);
      zone.classList.remove('is-dragover');
    });
  });
  input.addEventListener('change', () => {
    if (input.files && input.files.length > 0) form.requestSubmit();
  });
  zone.addEventListener('drop', event => {
    const files = event.dataTransfer?.files;
    if (!files || files.length === 0) return;
    try {
      const transfer = new DataTransfer();
      transfer.items.add(files[0]);
      input.files = transfer.files;
      form.requestSubmit();
    } catch {}
  });
});

// Shared global Command Palette (`⌘K` / `Ctrl+K`, `#command-palette`).
{
  const dialog = document.getElementById('command-palette');
  const input = dialog?.querySelector('[data-command-input]');
  const results = dialog?.querySelector('[data-command-results]');
  let fetchController = null;
  let searchTimer = null;
  let selectedIndex = 0;

  function renderCommandItems(groups) {
    if (!results) return;
    const flat = [];
    let html = '';
    for (const group of groups) {
      if (!group.items || group.items.length === 0) continue;
      html += `<p class="ui-command-dialog__group">${escapeText(group.label)}</p>`;
      for (const item of group.items) {
        const idx = flat.length;
        flat.push(item);
        const meta = item.meta ? `<span class="ui-command-item__meta">${escapeText(item.meta)}</span>` : '';
        html += `<a class="ui-command-item" href="${escapeAttr(item.href)}" role="option" data-command-idx="${idx}" aria-selected="${idx === 0}"><span class="ui-command-item__title">${escapeText(item.title)}</span>${meta}</a>`;
      }
    }
    if (flat.length === 0) {
      results.innerHTML = '<p class="ui-command-dialog__empty">No matching pages or records.</p>';
    } else {
      results.innerHTML = html;
    }
    selectedIndex = 0;
  }

  function escapeText(value) {
    return String(value ?? '').replace(/[&<>]/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' }[ch]));
  }

  function escapeAttr(value) {
    return escapeText(value).replace(/"/g, '&quot;');
  }

  function updateSelection(nextIndex) {
    if (!results) return;
    const items = [...results.querySelectorAll('.ui-command-item')];
    if (items.length === 0) return;
    selectedIndex = (nextIndex + items.length) % items.length;
    items.forEach((item, idx) => {
      const active = idx === selectedIndex;
      item.setAttribute('aria-selected', String(active));
      if (active) item.scrollIntoView({ block: 'nearest' });
    });
  }

  async function runCommandSearch(query) {
    if (!results) return;
    fetchController?.abort();
    fetchController = new AbortController();
    try {
      const params = new URLSearchParams();
      if (query.trim()) params.set('q', query.trim());
      const response = await fetch(`/admin/search?${params}`, {
        headers: { Accept: 'application/json' },
        credentials: 'same-origin',
        signal: fetchController.signal,
      });
      if (!response.ok) throw new Error('Search failed');
      const payload = await response.json();
      renderCommandItems(payload.groups || []);
    } catch (error) {
      if (error?.name === 'AbortError') return;
      results.innerHTML = '<p class="ui-command-dialog__empty">Search unavailable.</p>';
    }
  }

  function openCommandPalette() {
    if (!dialog || !input) return;
    if (!dialog.open) dialog.showModal();
    input.value = '';
    input.focus();
    runCommandSearch('');
  }

  if (dialog && input && results) {
    document.addEventListener('click', event => {
      if (event.target.closest('[data-command-open]')) {
        openCommandPalette();
      }
    });
    dialog.addEventListener('click', event => {
      if (event.target === dialog) dialog.close();
    });
    document.addEventListener('keydown', event => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        if (dialog.open) dialog.close();
        else openCommandPalette();
      }
    });
    input.addEventListener('input', () => {
      clearTimeout(searchTimer);
      const q = input.value;
      searchTimer = setTimeout(() => runCommandSearch(q), 140);
    });
    input.addEventListener('keydown', event => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        updateSelection(selectedIndex + 1);
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        updateSelection(selectedIndex - 1);
      } else if (event.key === 'Enter') {
        const active = results.querySelector('.ui-command-item[aria-selected="true"]');
        if (active) {
          event.preventDefault();
          dialog.close();
          window.location.assign(active.href);
        }
      }
    });
  }
}

// Hydrate `.ui-table` cells with `data-label` from `thead th` for responsive mobile cards.
document.querySelectorAll('table.ui-table').forEach(table => {
  const headers = [...table.querySelectorAll('thead th')].map(th => th.textContent.trim());
  if (headers.length === 0) return;
  table.querySelectorAll('tbody tr').forEach(row => {
    [...row.children].forEach((cell, idx) => {
      if (!cell.hasAttribute('data-label') && headers[idx] !== undefined) {
        cell.setAttribute('data-label', headers[idx]);
      }
    });
  });
  table.classList.add('ui-table--stacked');
});

// Bulk selection bar (`[data-bulk-form]`) on record tables.
document.querySelectorAll('[data-bulk-form]').forEach(form => {
  const bar = form.querySelector('[data-bulk-bar]');
  const countEl = form.querySelector('[data-bulk-count]');
  const selectAll = form.querySelector('[data-bulk-select-all]');
  const rowChecks = () => [...form.querySelectorAll('input[type="checkbox"][name="ids"]')];

  const sync = () => {
    const checks = rowChecks();
    const selected = checks.filter(box => box.checked).length;
    if (countEl) {
      countEl.textContent = selected === 1 ? '1 selected' : `${selected} selected`;
    }
    if (bar) {
      bar.hidden = selected === 0;
    }
    if (selectAll && checks.length > 0) {
      selectAll.checked = selected === checks.length;
      selectAll.indeterminate = selected > 0 && selected < checks.length;
    }
  };

  selectAll?.addEventListener('change', () => {
    const next = Boolean(selectAll.checked);
    rowChecks().forEach(box => {
      box.checked = next;
    });
    sync();
  });
  form.addEventListener('change', event => {
    if (event.target?.matches?.('input[type="checkbox"][name="ids"]')) {
      sync();
    }
  });
  sync();
});
