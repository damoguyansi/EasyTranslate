// 菜单栏弹窗入口：标签切换、全局快捷键、拖动、与 Rust 命令/事件对接
import { api } from '../ui/api.js';
import { $, $$, closeMenu, toast } from '../ui/dom.js';
import { hydrateIcons } from '../ui/icons.js';
import { createTabs } from '../app/tabs.js';
import { initWindowDrag } from '../app/drag.js';
import { state, loadSettings, saveSettings } from './state.js';
import { initTranslate } from './translate.js';
import { initJson } from './json.js';
import { initCodec } from './codec.js';
import { initPassword } from './password.js';
import { initAuth } from './auth.js';
import { initSettings } from './settings.js';

const TABS = ['translate', 'password', 'auth', 'json', 'codec'];
const views = {};
let current = '';
let tabs = null;

function markPinned(pinned) {
  const button = $('#pinBtn');
  if (!button) return;
  button.classList.toggle('on', !!pinned);
  button.title = pinned ? '已固定：失焦不隐藏' : '固定窗口（失焦不隐藏）';
}

/** 只负责视图切换，不碰标签滑块（滑块通过 onChange 回到这里）。 */
function activate(tab) {
  if (!views[tab]) tab = 'translate';
  if (current === tab) return;
  $$('.view').forEach((view) => view.classList.toggle('on', view.id === `view-${tab}`));
  const previous = current;
  current = tab;
  views[previous]?.onHide?.();
  views[tab]?.onShow?.();
  $('#settingsBtn')?.classList.toggle('on', tab === 'settings');
  if (TABS.includes(tab) && state.settings.lastTab !== tab) saveSettings({ lastTab: tab });
}

function switchTab(tab, { focus = true } = {}) {
  if (!views[tab]) tab = 'translate';
  if (TABS.includes(tab)) {
    tabs?.setIndicatorVisible(true);
    tabs?.select(tab);
    activate(tab);
  } else {
    tabs?.setIndicatorVisible(false);
    $$('#tabs button').forEach((button) => {
      button.classList.remove('on');
      button.setAttribute('aria-selected', 'false');
    });
    activate(tab);
  }
  if (focus) views[tab]?.focus?.();
}

async function boot() {
  hydrateIcons();
  if (api.mock || api.platform !== 'darwin') document.body.classList.add('no-vibrancy');
  await loadSettings();

  views.translate = initTranslate();
  views.json = initJson();
  views.codec = initCodec();
  views.password = initPassword();
  views.auth = initAuth();
  views.settings = initSettings();

  // 视图先就绪，再建标签块（initial 会触发 onChange → activate）
  const initial = TABS.includes(state.settings.lastTab) ? state.settings.lastTab : 'translate';
  tabs = createTabs({
    container: $('#tabs'),
    indicator: $('#tabInd'),
    buttons: $$('#tabs button'),
    initial,
    onChange: (tab) => activate(tab)
  });
  activate(initial);

  $('#tabs').addEventListener('click', (event) => {
    const button = event.target.closest('button[data-tab]');
    if (button) switchTab(button.dataset.tab);
  });

  $('#settingsBtn').addEventListener('click', () =>
    switchTab(current === 'settings' ? state.settings.lastTab : 'settings')
  );
  $('#captureBtn').addEventListener('click', () => {
    api.invoke('capture:start', { mode: 'annotate' }).catch(() => toast('截图将在 Phase 3 接入'));
  });

  const pinBtn = $('#pinBtn');
  pinBtn.addEventListener('click', async () => {
    const on = await api.invoke('popup:set-pinned', !pinBtn.classList.contains('on'));
    markPinned(!!on);
  });
  document.addEventListener('et:pinned', (event) => markPinned(event.detail));

  document.addEventListener('keydown', (event) => {
    const mod = event.metaKey || event.ctrlKey;
    if (event.key === 'Escape' && !event.defaultPrevented) {
      if (document.querySelector('.dialog-mask, .menu')) return closeMenu();
      if (current === 'settings') return switchTab(state.settings.lastTab);
      api.send('popup:hide');
      return;
    }
    if (mod && /^[1-5]$/.test(event.key)) {
      event.preventDefault();
      switchTab(TABS[Number(event.key) - 1]);
    } else if (mod && event.key === ',') {
      event.preventDefault();
      switchTab('settings');
    } else if (mod && event.key.toLowerCase() === 'w') {
      event.preventDefault();
      api.send('popup:hide');
    }
  });

  api.on('popup:shown', (msg = {}) => {
    if (msg.tab) switchTab(msg.tab, { focus: false });
    views[current]?.onReveal?.(msg);
    if (!msg.text && !msg.qr) views[current]?.focus?.(true);
  });
  api.on('capture:done', (msg = {}) => {
    if (msg.message) toast(msg.message);
  });
  api.on('auth:qr', (text) => {
    switchTab('auth');
    views.auth.onReveal({ qr: text });
  });

  // 拖动：标题栏与标签栏空白处；交互元素不触发
  initWindowDrag(api);

  switchTab(initial, { focus: false });
  requestAnimationFrame(() => tabs.refresh());
}

boot();