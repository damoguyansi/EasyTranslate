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
      <p class="hint">输入开启同步时设置的口令（至少 8 位，不是 Apple ID 密码）。口令只在本机用于解密，不会上传。</p>`;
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
          api.emit('sync:changed', {});
          await refreshSync();
        } catch (error) {
          toast(String(error.message || error), 'error');
          await refreshSync();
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
    const enabled = !!syncInfo.enabled;
    const unlocked = !!syncInfo.unlocked;
    $('#syncState').textContent = !enabled ? '未启用' : unlocked ? '已开启 · 已解锁' : '已开启 · 需要输入口令';
    $('#syncBadge').textContent = syncInfo.enabled ? (syncInfo.unlocked ? '●' : '🔒') : '';
    $('#syncService').textContent = !enabled
      ? '未配置'
      : syncInfo.kind === 'icloud'
        ? 'iCloud Drive（同一 Apple ID 自动同步）'
        : syncInfo.label || 'WebDAV';
    $('#syncConfig').textContent = enabled ? '更换' : '设置';
    $('#syncPasswordRow').hidden = !(syncInfo.enabled && syncInfo.kind === 'webdav');
    $('#syncLast').textContent = enabled ? (syncInfo.lastSync ? new Date(syncInfo.lastSync).toLocaleString() : '尚未同步') : '—';
    if (enabled && syncInfo.remember) $('#syncState').textContent += ' · 已记住';
    const actionRow = $('#syncActionRow');
    if (actionRow) actionRow.hidden = !enabled;
    $('#syncUnlock').hidden = !enabled || unlocked;
    $('#syncRun').hidden = !enabled || !unlocked;
    $('#syncOff').hidden = !enabled;
    $('#syncConflictRow').hidden = !(syncInfo.lastConflicts > 0);
    const errorEl = $('#syncError');
    if (errorEl) {
      if (syncInfo.lastError) {
        errorEl.hidden = false;
        const keyChanged = syncInfo.lastError.includes('口令') || syncInfo.lastError.includes('密钥');
        errorEl.textContent = keyChanged
          ? `同步口令与云端不一致或已变更：请点「输入口令并同步」，填写这台 Mac 原来使用的同步口令。`
          : `上次同步失败：${syncInfo.lastError}（本机数据未丢失，可重试）`;
      } else if (syncInfo.lastConflicts > 0) {
        errorEl.hidden = false;
        errorEl.textContent = `有 ${syncInfo.lastConflicts} 个账号两端内容不同，请点「选择版本」决定保留哪一边。`;
      } else {
        errorEl.hidden = true;
        errorEl.textContent = '';
      }
    }
  }

  $('#syncConfig').addEventListener('click', () => {
    if (syncInfo?.enabled) {
      toast('同步已开启。要更换方式或口令，请先点「关闭」；云端密文不会被删除。');
      return;
    }
    const body = document.createElement('div');
    body.innerHTML = `<div class="sync-intro"><b>只同步验证码（Auth）账号</b>，不同步密码、翻译或 JSON。两台 Mac 登录同一 Apple ID 后，都开启同步并填写<b>同一个同步口令</b>即可自动汇合；口令不是 Apple ID 密码。</div>
      <div class="seg sync-provider" data-provider>
        <button type="button" data-kind="icloud" class="on">iCloud Drive（推荐）</button>
        <button type="button" data-kind="webdav">WebDAV</button>
      </div>
      <div data-pane="icloud">
        <p class="hint sync-pane-hint">自动存到你的 iCloud Drive，无需填写服务器或 Apple ID。文件在离开这台 Mac 前已经加密，iCloud 只能看到密文。</p>
      </div>
      <div data-pane="webdav" hidden>
        <label class="row"><span class="label">服务器</span><input class="field" data-url placeholder="https://dav.jianguoyun.com/dav/" spellcheck="false" /></label>
        <label class="row"><span class="label">账号</span><input class="field" data-user autocomplete="username" spellcheck="false" /></label>
        <label class="row"><span class="label">应用密码</span><input type="password" class="field" data-passwd autocomplete="current-password" /></label>
        <div class="row"><span class="hint" style="flex:1">坚果云需使用「应用密码」</span><button type="button" class="btn ghost sm" data-test>测试连接</button></div>
      </div>
      <label class="row" style="margin-top:8px"><span class="label">同步口令<small>至少 8 位，两台 Mac 必须填同一个</small></span><input type="password" class="field" data-pass autocomplete="off" placeholder="自定一个同步口令" /></label>
      <label class="row"><span class="label">在这台 Mac 记住<small>密钥存入系统钥匙串，下次自动解锁</small></span>
        <span class="switch"><input type="checkbox" data-remember checked /><span></span></span></label>
      <details class="legacy-sync-repair">
        <summary>旧版同步文件修复（一般不用管）</summary>
        <label class="row"><span class="label">旧 salt</span><input class="field mono" data-legacy-salt placeholder="16 字节 salt 的 Base64" spellcheck="false" autocomplete="off" /></label>
        <p class="hint">只在提示「旧版本且缺少 salt」时使用：填写旧电脑 store.json 里的 settings.sync.salt；留空会先尝试读取本机旧配置。找不到旧 salt 时，启用时可按提示备份旧文件后重建。</p>
      </details>
      <p class="hint">端到端加密：口令只在本机派生密钥，忘记后无法找回，只能关闭同步后重新创建。</p>`;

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
      title: '开启验证码（Auth）同步',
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
        const legacySalt = body.querySelector('[data-legacy-salt]')?.value.trim() || '';
        const enable = async () => {
          const preview = await api.invoke('sync_preview', {
            provider,
            passphrase,
            ...(legacySalt ? { legacySalt } : {})
          });
          if (preview?.hasRemote && preview.remoteAccounts > 0) {
            const ok = await confirmDialog(
              '合并云端数据？',
              `云端 ${preview.remoteAccounts} 个账号，本机 ${preview.localAccounts} 个；将新增 ${preview.added} 个，冲突 ${preview.conflicts} 个（启用后可选择保留哪版）。`
            );
            if (!ok) return null;
          }
          return api.invoke('sync_enable', {
            provider,
            passphrase,
            remember,
            ...(legacySalt ? { legacySalt } : {})
          });
        };
        try {
          const result = await enable();
          if (!result) return false;
          toast(`同步已开启：${result.label}`);
          api.emit('sync:changed', result);
          await refreshSync();
          return true;
        } catch (error) {
          const message = String(error.message || error);
          if (!message.includes('缺少 salt')) {
            toast(message, 'error');
            return false;
          }
          const reset = await confirmDialog(
            '旧同步文件无法解密',
            '云端 auth.sync 来自旧版且没有 salt，本机也找不到旧 salt。可以把旧文件改名备份为 auth.sync.legacy-*.bak，再创建新的加密同步；旧文件里的账号不会被导入，本机账号会成为新同步的初始内容。',
            '备份并重建'
          );
          if (!reset) {
            toast(message, 'error');
            return false;
          }
          try {
            const archived = await api.invoke('sync_reset_legacy', { provider });
            const backups = archived?.backups || [];
            toast(backups.length ? `已备份旧同步文件：${backups.join('、')}` : '旧同步文件已不存在，将创建新同步');
            const result = await api.invoke('sync_enable', { provider, passphrase, remember });
            toast(`同步已开启：${result.label}`);
            api.emit('sync:changed', result);
            await refreshSync();
            return true;
          } catch (retryError) {
            toast(String(retryError.message || retryError), 'error');
            await refreshSync();
            return false;
          }
        }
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
    syncPassphrase('输入同步口令', '解锁并同步', (passphrase) => api.invoke('sync_unlock', { passphrase }));
  });

  $('#syncRun').addEventListener('click', async () => {
    if (!syncInfo?.enabled) return toast('请先配置同步服务');
    try {
      const result = await api.invoke('sync_run');
      toast(`已同步 ${result.accounts} 个账号${result.conflicts ? `，合并 ${result.conflicts} 个冲突` : ''}`);
      api.emit('sync:changed', result);
      await refreshSync();
    } catch (error) {
      toast(String(error.message || error), 'error');
      await refreshSync();
    }
    return undefined;
  });

  $('#syncOff').addEventListener('click', async () => {
    if (!syncInfo?.enabled) return;
    const ok = await confirmDialog(
      '关闭这台 Mac 的同步？',
      '只停用这台 Mac 的自动同步，不会删除 iCloud/WebDAV 里的云端密文，也不会删除本机验证码账号。之后重新开启并输入原同步口令即可继续。'
    );
    if (!ok) return;
    try {
      await api.invoke('sync_disable');
      toast('已关闭这台 Mac 的同步');
      api.emit('sync:changed', {});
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
              api.emit('sync:changed', {});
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
