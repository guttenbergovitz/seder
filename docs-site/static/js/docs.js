(() => {
  const root = document.documentElement;
  const THEME_KEY = 'seder-docs-theme';

  const syncThemeButtons = () => {
    const current = root.dataset.theme || 'royal';
    document.querySelectorAll('[data-theme-choice]').forEach(btn => {
      btn.setAttribute('aria-pressed', String(btn.dataset.themeChoice === current));
    });
  };
  syncThemeButtons();
  document.querySelectorAll('[data-theme-choice]').forEach(btn => {
    btn.addEventListener('click', () => {
      const next = btn.dataset.themeChoice;
      root.dataset.theme = next;
      try { localStorage.setItem(THEME_KEY, next); } catch {}
      syncThemeButtons();
    });
  });

  const menuBtn = document.querySelector('[data-docs-menu]');
  const sidebar = document.querySelector('[data-docs-sidebar]');
  menuBtn?.addEventListener('click', () => {
    const open = sidebar?.classList.toggle('is-open');
    menuBtn.setAttribute('aria-expanded', String(Boolean(open)));
  });

  // Upgrade prose tables to Seder's shared responsive mobile card table primitive.
  document.querySelectorAll('.docs-prose table').forEach(table => {
    const headers = [...table.querySelectorAll('thead th')].map(th => th.textContent.trim());
    if (headers.length === 0) return;
    table.classList.add('ui-table', 'ui-table--stacked');
    if (!table.parentElement?.classList.contains('ui-table-scroll')) {
      const wrap = document.createElement('div');
      wrap.className = 'ui-table-scroll docs-table-wrap';
      table.parentNode.insertBefore(wrap, table);
      wrap.appendChild(table);
    }
    table.querySelectorAll('tbody tr').forEach(row => {
      [...row.children].forEach((cell, idx) => {
        if (!cell.hasAttribute('data-label') && headers[idx] !== undefined) {
          cell.setAttribute('data-label', headers[idx]);
        }
      });
    });
  });

  // Search modal (⌘K / Ctrl+K) powered by Zola's search_index.en.js + elasticlunr.
  const dialog = document.querySelector('[data-search-dialog]');
  const openBtn = document.querySelector('[data-search-open]');
  const input = dialog?.querySelector('[data-search-input]');
  const resultsEl = dialog?.querySelector('[data-search-results]');
  let indexLoaded = false;
  let searchDocs = [];

  async function ensureIndex() {
    if (indexLoaded) return;
    indexLoaded = true;
    const base = root.dataset.baseUrl || '';
    try {
      const res = await fetch(`${base}/search_index.en.json`);
      if (!res.ok) return;
      const data = await res.json();
      const store = data?.documentStore?.docs || {};
      searchDocs = Object.entries(store).map(([url, doc]) => ({
        url,
        title: doc.title || url,
        body: doc.body || doc.description || '',
      }));
    } catch {}
  }

  function renderResults(query) {
    if (!resultsEl) return;
    const q = query.trim().toLowerCase();
    if (!q) {
      resultsEl.innerHTML = '<p class="ui-command-dialog__empty">Type to search guides, YAML options, APIs, and CLI commands.</p>';
      return;
    }
    const matches = searchDocs
      .filter(doc => doc.title.toLowerCase().includes(q) || doc.body.toLowerCase().includes(q))
      .slice(0, 10);
    if (matches.length === 0) {
      resultsEl.innerHTML = '<p class="ui-command-dialog__empty">No matching documentation pages.</p>';
      return;
    }
    resultsEl.innerHTML = matches
      .map(doc => {
        const snippet = doc.body.slice(0, 110).replace(/</g, '&lt;');
        const title = doc.title.replace(/</g, '&lt;');
        return `<a class="ui-command-item" href="${doc.url}"><span class="ui-command-item__title">${title}</span><span class="ui-command-item__meta">${snippet}</span></a>`;
      })
      .join('');
  }

  async function openSearch() {
    if (!dialog) return;
    dialog.showModal();
    input?.focus();
    await ensureIndex();
    renderResults(input?.value || '');
  }

  openBtn?.addEventListener('click', openSearch);
  input?.addEventListener('input', () => renderResults(input.value));
  dialog?.addEventListener('click', event => {
    if (event.target === dialog) dialog.close();
  });
  document.addEventListener('keydown', event => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      if (dialog?.open) dialog.close();
      else openSearch();
    }
  });
})();
