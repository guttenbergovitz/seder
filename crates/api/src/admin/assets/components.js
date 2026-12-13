function selectTab(tab) {
  const group = tab.closest('[data-tabs]');
  for (const item of group.querySelectorAll('[role=tab]')) {
    item.setAttribute('aria-selected', String(item === tab));
    item.tabIndex = item === tab ? 0 : -1;
    document.getElementById(item.getAttribute('aria-controls')).hidden = item !== tab;
  }
}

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
