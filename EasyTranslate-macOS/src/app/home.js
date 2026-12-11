// 首页功能布局：最多 5 个标签，可拖动排序、移除、从「更多」添加。
// 只负责标签栏的排列与编辑；视图切换仍由 main.js/tabs.js 负责。

import { api } from '../ui/api.js';
import { toast, openDialog } from '../ui/dom.js';

export const FEATURES = [
  { id: 'translate', label: '翻译' },
  { id: 'password', label: '密码' },
  { id: 'auth', label: 'Auth' },
  { id: 'json', label: 'JSON' },
  { id: 'codec', label: '编码' }
];

export const DEFAULT_HOME_TABS = FEATURES.map((feature) => feature.id);
const MAX_TABS = 5;

export function normalizeHomeTabs(value) {
  const list = Array.isArray(value) ? value.map(String) : [];
  const seen = new Set();
  const result = [];
  for (const id of list) {
    if (!FEATURES.some((feature) => feature.id === id) || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
    if (result.length >= MAX_TABS) break;
  }
  return result;
}

export function initHome({ container, settings, onChange }) {
  let order = normalizeHomeTabs(settings.homeTabs);
  if (!order.length) order = [...DEFAULT_HOME_TABS];
  let editing = false;
  let drag = null;

  const overflow = document.createElement('button');
  overflow.type = 'button';
  overflow.className = 'tab-overflow';
  overflow.textContent = '⋯';
  overflow.title = '更多功能';
  overflow.setAttribute('data-no-drag', '');
  container.append(overflow);

  const addButton = document.createElement('button');
  addButton.type = 'button';
  addButton.className = 'tab-add';
  addButton.textContent = '+';
  addButton.title = '添加功能';
  addButton.setAttribute('data-no-drag', '');
  container.append(addButton);

  const doneButton = document.createElement('button');
  doneButton.type = 'button';
  doneButton.className = 'tab-done';
  doneButton.textContent = '完成';
  doneButton.setAttribute('data-no-drag', '');
  container.append(doneButton);

  const tabButtons = () => Array.from(container.querySelectorAll('button[data-tab]'));

  function visibleOrder() {
    return tabButtons()
      .filter((button) => !button.hidden)
      .map((button) => button.dataset.tab)
      .filter((id) => order.includes(id));
  }

  function layout() {
    for (const button of tabButtons()) {
      const index = order.indexOf(button.dataset.tab);
      button.hidden = index < 0;
      button.classList.toggle('home-off', index < 0);
    }
    for (const id of order) {
      const button = tabButtons().find((item) => item.dataset.tab === id);
      if (button) container.insertBefore(button, overflow);
    }
    const hiddenCount = FEATURES.length - visibleOrder().length;
    overflow.hidden = editing || hiddenCount <= 0;
    addButton.hidden = !editing || visibleOrder().length >= MAX_TABS;
    doneButton.hidden = !editing;
    container.classList.toggle('editing', editing);
    for (const button of tabButtons()) {
      button.querySelector('.tab-remove')?.remove();
      if (editing && !button.hidden) {
        const remove = document.createElement('span');
        remove.className = 'tab-remove';
        remove.textContent = '×';
        remove.title = '移出首页';
        remove.addEventListener('pointerdown', (event) => event.stopPropagation());
        remove.addEventListener('click', (event) => {
          event.stopPropagation();
          if (visibleOrder().length <= 1) return toast('至少保留一个功能');
          order = visibleOrder().filter((id) => id !== button.dataset.tab);
          layout();
          return undefined;
        });
        button.append(remove);
      }
    }
  }

  async function persist() {
    const next = visibleOrder();
    if (!next.length) return;
    order = next;
    try {
      await api.invoke('settings:set', { homeTabs: order });
      onChange?.(order);
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
  }

  function enterEdit() {
    if (editing) return;
    editing = true;
    container.setAttribute('data-no-drag', '');
    layout();
  }

  function exitEdit(save) {
    if (!editing) return;
    editing = false;
    container.removeAttribute('data-no-drag');
    layout();
    if (save) persist();
  }

  function openMore() {
    const hidden = FEATURES.filter((feature) => !order.includes(feature.id));
    const body = document.createElement('div');
    body.className = 'home-picker';
    if (!hidden.length) {
      body.innerHTML = '<p class="muted">所有功能都已在首页</p>';
    } else {
      for (const feature of hidden) {
        const row = document.createElement('div');
        row.className = 'home-picker-row';
        row.innerHTML = `<span>${feature.label}</span>`;
        const add = document.createElement('button');
        add.type = 'button';
        add.className = 'btn sm';
        add.textContent = '添加';
        add.addEventListener('click', async () => {
          if (order.length >= MAX_TABS) return toast('首页已满 5 个，请先移除一个');
          order = [...visibleOrder(), feature.id];
          layout();
          await persist();
          add.disabled = true;
          add.textContent = '已添加';
          return undefined;
        });
        row.append(add);
        body.append(row);
      }
    }
    openDialog({
      title: '更多功能',
      body,
      okText: '完成',
      onOk: () => true
    });
  }

  overflow.addEventListener('click', openMore);
  addButton.addEventListener('click', openMore);
  doneButton.addEventListener('click', () => exitEdit(true));
  container.addEventListener('contextmenu', (event) => {
    if (event.target.closest('button[data-tab]')) return;
    event.preventDefault();
    enterEdit();
  });
  container.addEventListener('dblclick', (event) => {
    if (event.target.closest('button[data-tab]')) return;
    enterEdit();
  });
  document.addEventListener('keydown', (event) => {
    if (!editing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      exitEdit(false);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      exitEdit(true);
    }
  });
  document.addEventListener('home:edit', enterEdit);

  container.addEventListener('pointerdown', (event) => {
    if (!editing || event.button !== 0) return;
    const tab = event.target.closest('button[data-tab]');
    if (!tab || event.target.closest('.tab-remove')) return;
    event.preventDefault();
    drag = { tab, pointerId: event.pointerId };
    tab.setPointerCapture(event.pointerId);
    tab.classList.add('dragging');
  });
  container.addEventListener('pointermove', (event) => {
    if (!drag || event.pointerId !== drag.pointerId) return;
    const tabs = tabButtons().filter((button) => !button.hidden && button !== drag.tab);
    for (const other of tabs) {
      const rect = other.getBoundingClientRect();
      if (event.clientX > rect.left + rect.width / 2) {
        container.insertBefore(drag.tab, other.nextSibling);
      } else if (event.clientX < rect.left + rect.width / 2) {
        container.insertBefore(drag.tab, other);
      }
    }
  });
  container.addEventListener('pointerup', () => {
    if (!drag) return;
    drag.tab.classList.remove('dragging');
    drag = null;
  });

  layout();

  return {
    order: () => visibleOrder(),
    enterEdit,
    refresh: layout
  };
}