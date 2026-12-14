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
import { initHome } from '../app/home.js';

const TABS = ['translate', 'password', 'auth', 'json', 'codec'];
const views = {};
let current = '';
let tabs = null;
let home = null;
const visibleTabs = () => home?.order?.() || TABS;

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
  if (visibleTabs().includes(tab) && state.settings.lastTab !== tab) saveSettings({ lastTab: tab });
}

function switchTab(tab, { focus = true } = {}) {
  if (!views[tab]) tab = 'translate';
  if (visibleTabs().includes(tab)) {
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

function rebuildTabs() {
  tabs?.destroy?.();
  const order = visibleTabs();
  const preferred = order.includes(state.settings.lastTab)
    ? state.settings.lastTab
    : order[0] || 'translate';
  if (!order.includes(current)) current = '';
  const buttons = $$('#tabs button[data-tab]').filter((button) => !button.hidden);
  tabs = createTabs({
    container: $('#tabs'),
    indicator: $('#tabInd'),
    buttons,
    initial: order.includes(current) ? current : preferred,
    onChange: (tab) => activate(tab)
  });
  const initial = order.includes(state.settings.lastTab)
    ? state.settings.lastTab
    : order[0] || 'translate';
  switchTab(initial);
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

  // 视图先就绪，再按用户配置的首页布局建标签块
  home = initHome({
    container: $('#tabs'),
    settings: state.settings,
    onChange: () => rebuildTabs()
  });
  rebuildTabs();

  // 开发自检：在真实 WebView 中执行一次首页编辑/持久化验证，然后恢复原顺序
  window.__etHomeTest = async () => {
    const original = home.order().slice();
    const report = (payload) =>
      api.invoke('app:log', `HOME_TEST ${JSON.stringify(payload)}`).catch(() => {});
    if (original.length < 2) {
      await report({ ok: true, skipped: 'single-tab' });
      return;
    }
    try {
      home.enterEdit();
      const container = $('#tabs');
      const tabs = [...container.querySelectorAll('button[data-tab]')].filter((b) => !b.hidden);
      container.insertBefore(tabs[tabs.length - 1], tabs[0]);
      const expected = [...container.querySelectorAll('button[data-tab]')]
        .filter((b) => !b.hidden)
        .map((b) => b.dataset.tab);
      container.querySelector('.tab-done').click();
      await new Promise((resolve) => setTimeout(resolve, 250));
      const res = await api.invoke('settings:get');
      const saved = res?.settings?.homeTabs || [];
      await report({ ok: JSON.stringify(saved) === JSON.stringify(expected), saved, expected });
    } catch (error) {
      await report({ ok: false, error: String(error?.message || error) });
    } finally {
      await api.invoke('settings:set', { homeTabs: original }).catch(() => {});
      window.setTimeout(() => location.reload(), 300);
    }
  };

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

  // 开发自检：真实页面内执行 UI 操作（仅 Vite dev 下生效）
  if (import.meta.env.DEV) {
    const flags = await api.invoke('dev_flags').catch(() => []);
    if (flags.includes('syncui')) {
      const log = (payload) =>
        api.invoke('app:log', `SYNC_UI_TEST ${JSON.stringify(payload)}`).catch(() => {});
      try {
        switchTab('settings', { focus: false });
        await new Promise((resolve) => setTimeout(resolve, 250));
        $('#syncConfig')?.click();
        await new Promise((resolve) => setTimeout(resolve, 350));
        const icloudPane = document.querySelector('[data-pane="icloud"]');
        const webdavPane = document.querySelector('[data-pane="webdav"]');
        const initial = {
          dialog: !!document.querySelector('.dialog'),
          icloud: !!icloudPane && !icloudPane.hidden,
          webdav: !!webdavPane && !webdavPane.hidden
        };
        document.querySelector('[data-kind="webdav"]')?.click();
        await new Promise((resolve) => setTimeout(resolve, 200));
        await log({
          initial,
          switched: !!webdavPane && !webdavPane.hidden,
          fields: {
            url: !!document.querySelector('[data-url]'),
            username: !!document.querySelector('[data-user]'),
            password: !!document.querySelector('[data-passwd]'),
            test: !!document.querySelector('[data-test]')
          }
        });
      } catch (error) {
        await log({ error: String(error) });
      }
    }
  }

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