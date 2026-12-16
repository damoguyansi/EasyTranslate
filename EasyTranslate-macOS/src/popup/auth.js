// 验证码视图（TOTP）：账号元数据来自 Rust，验证码由 Rust 每秒批量计算；
// 粘贴/扫码/手动添加、Google Authenticator 批量导入、搜索、拖拽排序、备注。
import { api } from '../ui/api.js';
import { $, esc, toast, copyText, showMenu, openDialog, confirmDialog } from '../ui/dom.js';
import { icon } from '../ui/icons.js';

const RING = 2 * Math.PI * 8.5;
const PALETTE = ['#0a84ff', '#5e5ce6', '#bf5af2', '#ff375f', '#ff9f0a', '#30b0c7', '#34c759', '#ac8e68', '#64d2ff', '#ff6b3d'];

function avatarColor(name) {
  let h = 0;
  for (const ch of String(name || '')) h = (h * 31 + ch.codePointAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length];
}

function initial(name) {
  const c = Array.from(String(name || '?').trim())[0] || '?';
  return c.toUpperCase();
}

export function initAuth() {
  const list = $('#authList');
  const search = $('#authSearch');
  let accounts = [];
  let timer = null;

  function applyAccounts(next) {
    if (Array.isArray(next)) accounts = next;
    render();
  }

  async function load() {
    try {
      const result = await api.invoke('auth:list');
      accounts = result?.accounts || [];
      if (result?.migrated) toast('已从旧版导入验证码账号');
    } catch (error) {
      accounts = [];
      toast(String(error.message || error), 'error');
    }
    render();
  }

  function visible() {
    const q = search.value.trim().toLowerCase();
    if (!q) return accounts;
    return accounts.filter((a) => `${a.issuer} ${a.account} ${a.remark || ''}`.toLowerCase().includes(q));
  }

  function render() {
    const items = visible();
    if (!accounts.length) {
      list.innerHTML = `<div class="empty">${icon('shield')}
        <span>还没有验证码账号</span>
        <span>复制二维码图片后按 <span class="kbd">⌘V</span>，或点击「扫码」框选屏幕上的二维码<br/>支持 Google Authenticator 导出的批量迁移二维码</span></div>`;
      return;
    }
    if (!items.length) {
      list.innerHTML = '<div class="empty">没有匹配的账号</div>';
      return;
    }
    list.innerHTML =
      items
        .map(
          (a) => `<div class="a-item" data-id="${esc(a.id)}">
        <span class="a-avatar" style="--c:${avatarColor(a.issuer)}" title="拖动排序">${esc(initial(a.issuer))}<span class="grip">${icon('grip')}</span></span>
        <div class="a-meta"><div class="a-issuer">${esc(a.issuer)}</div>
          <div class="a-account">${esc(a.account)}${a.remark ? `<span class="remark">${esc(a.remark)}</span>` : ''}</div></div>
        <button class="a-code" title="点击复制">------</button>
        <svg class="ring" viewBox="0 0 22 22"><circle class="bg" cx="11" cy="11" r="8.5"/><circle class="fg" cx="11" cy="11" r="8.5" stroke-dasharray="${RING}"/></svg>
      </div>`
        )
        .join('') + '<div class="auth-tip">点击验证码复制 · 右键编辑备注或删除</div>';
    tick();
  }

  async function tick() {
    if (!accounts.length) return;
    let codes = [];
    try {
      const result = await api.invoke('auth:tick');
      codes = result?.codes || [];
    } catch {
      return;
    }
    if (!codes.length) return;
    const byId = new Map(codes.map((c) => [c.id, c]));
    for (const row of list.querySelectorAll('.a-item')) {
      const info = byId.get(row.dataset.id);
      if (!info) continue;
      const code = String(info.code || '------');
      const left = Number(info.remaining) || 0;
      const period = Number(info.period) || 30;
      const urgent = left <= 5;
      const button = row.querySelector('.a-code');
      const pretty =
        code.length === 6
          ? code.slice(0, 3) + ' ' + code.slice(3)
          : code.length === 8
            ? code.slice(0, 4) + ' ' + code.slice(4)
            : code;
      if (button.textContent !== pretty) button.textContent = pretty;
      button.dataset.code = code;
      button.classList.toggle('urgent', urgent);
      const ring = row.querySelector('.ring');
      ring.classList.toggle('urgent', urgent);
      ring.querySelector('.fg').style.strokeDashoffset = String(RING * (1 - left / period));
      ring.setAttribute('aria-label', `${left} 秒后刷新`);
      row.title = `${left} 秒后刷新`;
    }
  }

  async function addPayload(text) {
    const result = await api.invoke('auth:add-payload', text);
    applyAccounts(result?.accounts);
    search.value = '';
    const imported = result?.imported || 1;
    render();
    toast(imported > 1 ? `已导入 ${imported} 个账号` : '已添加账号');
  }

  async function addFromClipboard() {
    try {
      const result = await api.invoke('auth:paste');
      applyAccounts(result?.accounts);
      search.value = '';
      render();
      toast(result?.imported > 1 ? `已导入 ${result.imported} 个账号` : '已从剪贴板添加');
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
  }

  function manualDialog() {
    openDialog({
      title: '手动添加账号',
      okText: '添加',
      body: `<div class="row"><label>服务名称</label><input name="issuer" class="field" placeholder="例如 GitHub" /></div>
        <div class="row"><label>账号</label><input name="account" class="field" placeholder="例如 me@example.com" /></div>
        <div class="row"><label>密钥（Base32）</label><input name="secret" class="field mono" placeholder="JBSW Y3DP EHPK 3PXP" autocomplete="off" required /></div>
        <div class="row" style="grid-template-columns:1fr 1fr 1fr;gap:6px">
          <select name="digits" class="field"><option value="6">6 位</option><option value="8">8 位</option></select>
          <select name="period" class="field"><option value="30">30 秒</option><option value="60">60 秒</option></select>
          <select name="algorithm" class="field"><option>SHA1</option><option>SHA256</option><option>SHA512</option></select>
        </div>`,
      onOk: async (form) => {
        const fields = Object.fromEntries(new FormData(form));
        const result = await api.invoke('auth:add-manual', fields);
        applyAccounts(result?.accounts);
        render();
        toast(`已添加 ${fields.issuer || fields.account || '账号'}`);
      }
    });
  }

  function editRemark(account) {
    openDialog({
      title: `备注 · ${account.issuer}`,
      okText: '保存',
      body: `<div class="row"><input name="remark" class="field" maxlength="20" placeholder="20 字以内，留空则清除" value="${esc(account.remark || '')}" /></div>`,
      onOk: async (form) => {
        const remark = new FormData(form).get('remark');
        const result = await api.invoke('auth:update', account.id, undefined, undefined, remark);
        applyAccounts(result?.accounts);
        render();
      }
    });
  }

  function rename(account) {
    openDialog({
      title: '编辑名称',
      okText: '保存',
      body: `<div class="row"><label>服务名称</label><input name="issuer" class="field" value="${esc(account.issuer)}" /></div>
        <div class="row"><label>账号</label><input name="account" class="field" value="${esc(account.account)}" /></div>`,
      onOk: async (form) => {
        const fields = Object.fromEntries(new FormData(form));
        const result = await api.invoke('auth:update', account.id, fields.issuer, fields.account, undefined);
        applyAccounts(result?.accounts);
        render();
      }
    });
  }

  list.addEventListener('click', (event) => {
    const code = event.target.closest('.a-code');
    if (code?.dataset.code) copyText(code.dataset.code, '验证码已复制');
  });

  list.addEventListener('contextmenu', (event) => {
    const row = event.target.closest('.a-item');
    const account = row && accounts.find((item) => item.id === row.dataset.id);
    if (!account) return;
    event.preventDefault();
    showMenu(event.clientX, event.clientY, [
      { label: '复制验证码', action: () => copyText(row.querySelector('.a-code').dataset.code, '验证码已复制') },
      { label: '编辑名称…', action: () => rename(account) },
      { label: account.remark ? '修改备注…' : '添加备注…', action: () => editRemark(account) },
      '-',
      {
        label: '删除',
        danger: true,
        action: async () => {
          if (!(await confirmDialog('删除账号', `确定删除「${account.issuer}${account.account ? ' · ' + account.account : ''}」？删除后无法恢复。`, '删除'))) return;
          const result = await api.invoke('auth:remove', account.id);
          applyAccounts(result?.accounts);
          render();
          toast('已删除');
        }
      }
    ]);
  });

  /* ---------- 拖拽排序（仅在未搜索时） ---------- */
  list.addEventListener('pointerdown', (event) => {
    const grip = event.target.closest('.a-avatar');
    if (!grip || event.button !== 0 || search.value.trim()) return;
    const row = grip.closest('.a-item');
    event.preventDefault();
    row.setPointerCapture(event.pointerId);
    row.classList.add('dragging');
    let moved = false;
    const move = (ev) => {
      const others = [...list.querySelectorAll('.a-item:not(.dragging)')];
      const next = others.find((other) => ev.clientY < other.getBoundingClientRect().top + other.offsetHeight / 2);
      if (next && next !== row.nextElementSibling) {
        list.insertBefore(row, next);
        moved = true;
      } else if (!next && row !== others[others.length - 1]?.nextElementSibling) {
        others[others.length - 1]?.after(row);
        moved = true;
      }
    };
    const up = async () => {
      row.removeEventListener('pointermove', move);
      row.removeEventListener('pointerup', up);
      row.removeEventListener('pointercancel', up);
      row.classList.remove('dragging');
      if (!moved) return;
      const ids = [...list.querySelectorAll('.a-item')].map((item) => item.dataset.id);
      try {
        const result = await api.invoke('auth:reorder', ids);
        applyAccounts(result?.accounts);
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
    };
    row.addEventListener('pointermove', move);
    row.addEventListener('pointerup', up);
    row.addEventListener('pointercancel', up);
  });

  search.addEventListener('input', render);
  $('#authPaste').addEventListener('click', addFromClipboard);
  $('#authScan').addEventListener('click', () => api.invoke('capture:start', { mode: 'qr' }));
  $('#authAdd').addEventListener('click', manualDialog);
  document.addEventListener('paste', (event) => {
    if (!$('#view-auth').classList.contains('on') || event.target === search) return;
    event.preventDefault();
    addFromClipboard();
  });

  // Auth 同步状态条：解锁 / 立即同步 / 自动拉取
  const syncBanner = $('#authSync');
  const syncText = $('#authSyncText');
  const syncAction = $('#authSyncAction');
  let lastPull = 0;
  let restoreTried = false;

  async function refreshSyncBanner() {
    if (!syncBanner) return;
    try {
      let info = await api.invoke('sync_status');
      if (info?.enabled && !info.unlocked && info.remember && !restoreTried) {
        restoreTried = true;
        const restored = await api.invoke('sync_restore').catch(() => false);
        if (restored) info = await api.invoke('sync_status');
      }
      if (!info?.enabled) {
        syncBanner.hidden = true;
        return;
      }
      syncBanner.hidden = false;
      if (info.unlocked) {
        const suffix = info.lastError
          ? ' · 上次失败，可重试'
          : info.lastConflicts
            ? ` · 合并 ${info.lastConflicts} 个冲突`
            : '';
        const name = info.kind === 'icloud' ? 'iCloud 同步' : 'Auth 同步';
        syncText.textContent = info.lastSync
          ? `${name}已解锁 · 最近同步 ${new Date(info.lastSync).toLocaleTimeString()}${suffix}`
          : `${name}已解锁${suffix}`;
        syncAction.textContent = info.lastError ? '重试同步' : '立即同步';
      } else {
        const name = info.kind === 'icloud' ? 'iCloud 同步' : `Auth 同步（${info.label || '已配置'}）`;
        syncText.textContent = `${name}已锁定，输入同步口令后拉取/推送`;
        syncAction.textContent = '解锁并同步';
      }
    } catch {
      syncBanner.hidden = true;
    }
  }

  async function unlockSync() {
    const body = document.createElement('div');
    body.innerHTML = `<label class="row"><span class="label">同步口令</span><input type="password" class="field" data-pass autocomplete="off" /></label>
      <p class="hint">输入开启同步时设置的同步口令（不是 Apple ID 密码）；口令只在本机用于解密，不会上传。</p>`;
    openDialog({
      title: '解锁 Auth 同步',
      body,
      okText: '解锁',
      onOk: async () => {
        const passphrase = body.querySelector('[data-pass]').value;
        if (!passphrase) return false;
        try {
          await api.invoke('sync_unlock', { passphrase });
          await load();
          await refreshSyncBanner();
          toast('已解锁并同步');
        } catch (error) {
          toast(String(error.message || error), 'error');
          return false;
        }
        return true;
      }
    });
  }

  syncAction?.addEventListener('click', async () => {
    try {
      const info = await api.invoke('sync_status');
      if (!info.unlocked) return unlockSync();
      const result = await api.invoke('sync_run');
      await load();
      await refreshSyncBanner();
      toast(`已同步 ${result.accounts} 个账号`);
    } catch (error) {
      toast(String(error.message || error), 'error');
      await refreshSyncBanner();
    }
    return undefined;
  });

  async function autoPullSync() {
    try {
      const info = await api.invoke('sync_status');
      if (!info?.enabled || !info.unlocked) return;
      if (Date.now() - lastPull < 60000) return;
      lastPull = Date.now();
      await api.invoke('sync_run');
      await load();
      await refreshSyncBanner();
    } catch {
      // 网络目录不可用时静默失败，下次再试
    }
  }

  api.on('sync:changed', () => {
    refreshSyncBanner();
    if (everShown) load();
  });
  api.on('sync:error', (payload = {}) => {
    if (payload.message) toast(`同步失败：${payload.message}`, 'error');
  });

  // 延迟到首次真正显示 Auth 视图再读钥匙串：避免启动预热就弹系统授权
  let everShown = false;

  function start() {
    if (!everShown || document.hidden) return;
    // 每次真正显示 Auth 都重新取账号元数据：后台/设置页同步完成后列表不会停留在旧快照。
    load();
    clearInterval(timer);
    timer = setInterval(tick, 1000);
  }

  function startIfVisibleAuth() {
    if (document.hidden) return;
    if (!$('#view-auth').classList.contains('on')) return;
    start();
  }

  api.on('popup:shown', () => {
    everShown = true;
    startIfVisibleAuth();
    refreshSyncBanner();
    autoPullSync();
  });
  document.addEventListener('visibilitychange', startIfVisibleAuth);

  return {
    focus: () => {},
    onShow() {
      start();
      refreshSyncBanner();
      autoPullSync();
    },
    onHide() {
      clearInterval(timer);
    },
    async onReveal(msg) {
      if (msg.qr === undefined) return;
      if (!msg.qr) return toast('选区中没有识别到二维码', 'error');
      try {
        await addPayload(msg.qr);
      } catch (error) {
        toast(error.message, 'error');
      }
    }
  };
}
