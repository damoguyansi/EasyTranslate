// 设置视图：开机启动、外观、翻译偏好、快捷键录制、权限状态
import { api } from '../ui/api.js';
import { $, $$, esc, toast, openDialog, confirmDialog } from '../ui/dom.js';
import { LANGUAGES } from '../core/language.js';
import { state, saveSettings } from './state.js';
import { eventToAccelerator, formatAccelerator } from './accelerator.js';

const REPO = 'https://github.com/damoguyansi/EasyTranslate';

export function initSettings() {
  $('#editHome')?.addEventListener('click', () => document.dispatchEvent(new Event('home:edit')));
  const s = () => state.settings;
  let recording = null;

  /* 通用 */
  const login = $('#setLogin');
  login.addEventListener('change', () => saveSettings({ launchAtLogin: login.checked }));
  $('#setTheme').addEventListener('click', (e) => {
    const v = e.target.dataset.v;
    if (!v) return;
    saveSettings({ theme: v }).then(sync);
  });

  /* 翻译 */
  const foreign = $('#setForeign');
  foreign.innerHTML = LANGUAGES.filter((l) => !l.code.startsWith('zh'))
    .map((l) => `<option value="${l.code}">${l.name}</option>`)
    .join('');
  foreign.addEventListener('change', () => saveSettings({ translate: { foreignTarget: foreign.value } }));
  const autoCopy = $('#setAutoCopy');
  autoCopy.addEventListener('change', () => saveSettings({ translate: { autoCopy: autoCopy.checked } }));

  /* 快捷键 */
  function renderShortcuts(failed = []) {
    $$('.shortcut').forEach((b) => {
      if (b === recording) return;
      const acc = s().shortcuts?.[b.dataset.action];
      b.textContent = acc ? formatAccelerator(acc) : '未设置';
      b.classList.toggle('conflict', failed.includes(b.dataset.action));
      b.title = failed.includes(b.dataset.action) ? '该快捷键已被其它应用占用' : '点击修改';
    });
  }

  function stopRecording() {
    if (!recording) return;
    recording.classList.remove('recording');
    recording = null;
    api.invoke('shortcuts:resume');
    renderShortcuts();
  }

  $('#shortcutGroup').addEventListener('click', (e) => {
    const b = e.target.closest('.shortcut');
    if (!b) return;
    if (recording === b) return stopRecording();
    stopRecording();
    recording = b;
    b.classList.add('recording');
    b.textContent = '请按下快捷键…';
    api.invoke('shortcuts:suspend');
  });

  document.addEventListener(
    'keydown',
    async (e) => {
      if (!recording) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.key === 'Escape') return stopRecording();
      const action = recording.dataset.action;
      if (e.key === 'Backspace' || e.key === 'Delete') {
        const btn = recording;
        recording = null;
        btn.classList.remove('recording');
        const res = await saveSettings({ shortcuts: { [action]: '' } });
        renderShortcuts(res?.failed);
        return;
      }
      const acc = eventToAccelerator(e);
      if (!acc) return; // 只按了修饰键
      const dup = Object.entries(s().shortcuts || {}).find(([k, v]) => k !== action && v === acc);
      if (dup) {
        toast('该快捷键已用于其它功能', 'error');
        return;
      }
      const btn = recording;
      recording = null;
      btn.classList.remove('recording');
      const res = await saveSettings({ shortcuts: { [action]: acc } });
      renderShortcuts(res?.failed || []);
      if (res?.failed?.includes(action)) toast('快捷键注册失败，可能已被占用', 'error');
      else toast('快捷键已更新');
    },
    true
  );

  /* 权限 */
  async function refreshPerms() {
    const p = await api.invoke('app:permissions');
    if (!p) return;
    const render = (el, ok, kind) => {
      el.innerHTML = ok
        ? '<span class="dot ok"></span><span class="muted">已授权</span>'
        : `<span class="dot no"></span><button class="btn sm" data-perm="${kind}">去授权</button>`;
    };
    render($('#permScreen'), p.screen === 'granted', 'screen');
    render($('#permAx'), !!p.accessibility, 'accessibility');
  }
  $('#view-settings').addEventListener('click', (e) => {
    const b = e.target.closest('[data-perm]');
    if (b) api.invoke('app:open-permission', b.dataset.perm);
  });

  /* 关于 */
  $('#openRepo').addEventListener('click', () => api.invoke('app:open-external', REPO));
  $('#quitApp').addEventListener('click', () => api.send('app:quit'));

  function sync() {
    login.checked = !!(s().launchAtLogin || state.loginItem);
    $$('#setTheme button').forEach((b) => b.classList.toggle('on', b.dataset.v === (s().theme || 'system')));
    foreign.value = s().translate?.foreignTarget || 'en';
    autoCopy.checked = !!s().translate?.autoCopy;
    $('#appVersion').textContent = state.version ? `v${state.version}` : '';
    renderShortcuts();
  }


  /* Auth 加密同步：iCloud Drive / WebDAV */
  let syncInfo = null;

  const providerOf = (body) => {
    const kind = body.querySelector('[data-kind].on')?.dataset.kind || 'icloud';
    if (kind === 'icloud') return { kind: 'icloud' };
    return {
      kind: 'webdav',
      url: body.querySelector('[data-url]').value.trim(),
      username: body.querySelector('[data-user]').value.trim(),
      password: body.querySelector('[data-passwd]').value
    };
  };

  const syncPassphrase = (title, okText, action) => {
    const body = document.createElement('div');
    body.innerHTML = `<label class="row"><span class="label">同步口令</span><input type="password" class="field" data-pass autocomplete="off" /></label>
      <p class="hint">至少 8 位；忘记口令将无法恢复同步数据</p>`;
    openDialog({
      title,
      body,
      okText,
      onOk: async () => {
        const passphrase = body.querySelector('[data-pass]').value;
        if (passphrase.trim().length < 8) {
          toast('同步口令至少 8 位', 'error');
          return false;
        }
        try {
          await action(passphrase);
          await refreshSync();
        } catch (error) {
          toast(String(error.message || error), 'error');
          return false;
        }
        return true;
      }
    });
  };

  async function refreshSync() {
    try {
      syncInfo = await api.invoke('sync_status');
    } catch {
      syncInfo = null;
    }
    if (!syncInfo) return;
    $('#syncState').textContent = !syncInfo.enabled
      ? '未启用'
      : syncInfo.unlocked
        ? '已启用 · 已解锁'
        : '已启用 · 已锁定';
    $('#syncBadge').textContent = syncInfo.enabled ? (syncInfo.unlocked ? '●' : '🔒') : '';
    $('#syncService').textContent = syncInfo.enabled ? syncInfo.label || '已配置' : '未配置';
    $('#syncPasswordRow').hidden = !(syncInfo.enabled && syncInfo.kind === 'webdav');
    $('#syncLast').textContent = syncInfo.lastSync
      ? new Date(syncInfo.lastSync).toLocaleString()
      : '—';
    if (syncInfo.remember) $('#syncState').textContent += ' · 已记住此设备';
    $('#syncConflictRow').hidden = !(syncInfo.lastConflicts > 0);
    const errorEl = $('#syncError');
    if (errorEl) {
      if (syncInfo.lastError) {
        errorEl.hidden = false;
        errorEl.textContent = `上次同步失败：${syncInfo.lastError}（本地数据未丢失，可重试）`;
      } else if (syncInfo.lastConflicts > 0) {
        errorEl.hidden = false;
        errorEl.textContent = `上次同步合并了 ${syncInfo.lastConflicts} 个冲突（已取较新版本）`;
      } else {
        errorEl.hidden = true;
        errorEl.textContent = '';
      }
    }
  }

  $('#syncConfig').addEventListener('click', () => {
    if (syncInfo?.enabled) {
      toast('同步已启用；更换服务请先关闭同步');
      return;
    }
    const body = document.createElement('div');
    body.innerHTML = `<div class="seg" data-provider>
        <button type="button" data-kind="icloud" class="on">iCloud Drive</button>
        <button type="button" data-kind="webdav">WebDAV</button>
      </div>
      <div data-pane="icloud">
        <p class="hint">将保存在 iCloud Drive/EasyTranslate/auth.sync，由系统自动同步；无需填写账号。</p>
      </div>
      <div data-pane="webdav" hidden>
        <label class="row"><span class="label">服务器</span><input class="field" data-url placeholder="https://dav.jianguoyun.com/dav/" spellcheck="false" /></label>
        <label class="row"><span class="label">账号</span><input class="field" data-user autocomplete="username" spellcheck="false" /></label>
        <label class="row"><span class="label">应用密码</span><input type="password" class="field" data-passwd autocomplete="current-password" /></label>
        <div class="row"><span class="hint" style="flex:1">坚果云需使用「应用密码」</span><button type="button" class="btn ghost sm" data-test>测试连接</button></div>
      </div>
      <label class="row" style="margin-top:8px"><span class="label">同步口令</span><input type="password" class="field" data-pass autocomplete="off" /></label>
      <label class="row"><span class="label">在此 Mac 记住<small>密钥存入钥匙串，自动恢复</small></span>
        <span class="switch"><input type="checkbox" data-remember checked /><span></span></span></label>
      <p class="hint">口令至少 8 位；文件用口令派生密钥加密，云端只存密文</p>`;

    const setKind = (kind) => {
      body.querySelectorAll('[data-kind]').forEach((button) => button.classList.toggle('on', button.dataset.kind === kind));
      body.querySelector('[data-pane="icloud"]').hidden = kind !== 'icloud';
      body.querySelector('[data-pane="webdav"]').hidden = kind !== 'webdav';
    };
    body.querySelector('[data-provider]').addEventListener('click', (event) => {
      const kind = event.target.closest('[data-kind]')?.dataset.kind;
      if (kind) setKind(kind);
    });
    body.querySelector('[data-test]').addEventListener('click', async (event) => {
      event.preventDefault();
      try {
        const result = await api.invoke('sync_test', { provider: providerOf(body) });
        toast(result.message || '连接成功');
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
    });

    openDialog({
      title: '配置 Auth 加密同步',
      body,
      okText: '启用',
      onOk: async () => {
        const provider = providerOf(body);
        if (provider.kind === 'webdav' && (!provider.url || !provider.username)) {
          toast('请填写 WebDAV 地址与账号', 'error');
          return false;
        }
        const passphrase = body.querySelector('[data-pass]').value;
        if (passphrase.trim().length < 8) {
          toast('同步口令至少 8 位', 'error');
          return false;
        }
        const remember = !!body.querySelector('[data-remember]')?.checked;
        try {
          const preview = await api
            .invoke('sync_preview', { provider, passphrase })
            .catch(() => null);
          if (preview?.hasRemote && preview.remoteAccounts > 0) {
            const ok = await confirmDialog(
              '合并云端数据？',
              `云端 ${preview.remoteAccounts} 个账号，本机 ${preview.localAccounts} 个；将新增 ${preview.added} 个，冲突 ${preview.conflicts} 个（启用后可选择保留哪版）。`
            );
            if (!ok) return false;
          }
          const result = await api.invoke('sync_enable', { provider, passphrase, remember });
          toast(`同步已启用：${result.label}`);
          await refreshSync();
        } catch (error) {
          toast(String(error.message || error), 'error');
          return false;
        }
        return true;
      }
    });
  });

  $('#syncPassword').addEventListener('click', () => {
    const body = document.createElement('div');
    body.innerHTML = `<label class="row"><span class="label">新的应用密码</span><input type="password" class="field" data-pass autocomplete="off" /></label>
      <p class="hint">用于 WebDAV 认证；会先测试读写再保存到钥匙串</p>`;
    openDialog({
      title: '更新 WebDAV 密码',
      body,
      okText: '保存',
      onOk: async () => {
        const password = body.querySelector('[data-pass]').value;
        if (!password.trim()) {
          toast('密码不能为空', 'error');
          return false;
        }
        try {
          await api.invoke('sync_update_webdav_password', { password });
          toast('密码已更新');
          await refreshSync();
        } catch (error) {
          toast(String(error.message || error), 'error');
          return false;
        }
        return true;
      }
    });
  });

  $('#syncUnlock').addEventListener('click', () => {
    if (!syncInfo?.enabled) return toast('请先配置同步服务');
    syncPassphrase('解锁同步', '解锁', (passphrase) => api.invoke('sync_unlock', { passphrase }));
  });

  $('#syncRun').addEventListener('click', async () => {
    if (!syncInfo?.enabled) return toast('请先配置同步服务');
    try {
      const result = await api.invoke('sync_run');
      toast(`已同步 ${result.accounts} 个账号${result.conflicts ? `，合并 ${result.conflicts} 个冲突` : ''}`);
      await refreshSync();
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });

  $('#syncOff').addEventListener('click', async () => {
    if (!syncInfo?.enabled) return;
    const ok = await confirmDialog('关闭同步？', '关闭后云端密文仍保留，但本机不再自动同步。');
    if (!ok) return;
    try {
      await api.invoke('sync_disable');
      toast('同步已关闭');
      await refreshSync();
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
  });

  $('#syncResolve').addEventListener('click', async () => {
    try {
      const data = await api.invoke('sync_conflicts');
      const conflicts = data?.conflicts || [];
      if (!conflicts.length) return toast('没有待处理的冲突');
      const body = document.createElement('div');
      body.className = 'home-picker';
      for (const item of conflicts) {
        const row = document.createElement('div');
        row.className = 'home-picker-row';
        row.innerHTML = `<span>${esc(item.issuer || item.id)}<small class="muted"> · 本机/云端都改过</small></span>`;
        const actions = document.createElement('div');
        actions.style.display = 'flex';
        actions.style.gap = '6px';
        for (const choice of ['local', 'remote']) {
          const button = document.createElement('button');
          button.type = 'button';
          button.className = 'btn sm';
          button.textContent = choice === 'local' ? '保留本机' : '保留云端';
          button.addEventListener('click', async () => {
            try {
              await api.invoke('sync_resolve', { id: item.id, choice });
              row.innerHTML = `<span>${esc(item.issuer || item.id)}<small class="muted"> · 已处理</small></span>`;
              await refreshSync();
            } catch (error) {
              toast(String(error.message || error), 'error');
            }
          });
          actions.append(button);
        }
        row.append(actions);
        body.append(row);
      }
      openDialog({ title: '处理同步冲突', body, okText: '关闭', onOk: () => true });
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });

  sync();
  refreshSync();
  return {
    onShow() {
      sync();
      refreshPerms();
      refreshSync();
    },
    onHide: stopRecording,
    focus() {}
  };
}
