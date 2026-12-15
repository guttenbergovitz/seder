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
