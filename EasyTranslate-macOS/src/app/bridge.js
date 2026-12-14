// 前端桥接：统一封装 Tauri invoke / listen，并在浏览器预览时退化为内存 mock。
// 旧通道名在 LEGACY 中做了参数适配，功能模块可按阶段迁移到新命令。

import { invoke as coreInvoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

const isTauri = typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);

/** docId 形如 `doc-<seq>-<clock>`；其余字符串按文本兼容入口处理。 */
const isDocId = (value) => typeof value === 'string' && /^doc-[0-9a-f]+-[0-9a-f]+$/.test(value);
const docArg = (value) => (isDocId(value) ? { docId: value } : { text: value == null ? '' : String(value) });
const diffArg = (value, field) =>
  isDocId(value)
    ? { [`${field}DocId`]: value }
    : { [field]: value == null ? '' : String(value) };

/** 旧通道 → 新命令的参数适配（按位置参数转命名参数）。 */
const LEGACY = {
  'settings:get': () => ['settings_get', {}],
  'settings:set': (patch) => ['settings_set', { patch }],
  'draft:get': (key) => ['draft_get', { key }],
  'draft:set': (key, value) => ['draft_set', { key, value }],
  'popup:set-pinned': (pinned) => ['popup_set_pinned', { pinned }],
  'workspace:open': (payload) => ['workspace_open', { payload }],
  'workspace:meta': () => ['workspace_meta', {}],
  'workspace:toggle-pin': () => ['workspace_toggle_pin', {}],
  'shortcuts:suspend': () => ['shortcuts_suspend', {}],
  'shortcuts:resume': () => ['shortcuts_resume', {}],
  'shortcuts:validate': (accelerator) => ['shortcuts_validate', { accelerator }],
  'app:permissions': () => ['app_permissions', {}],
  'app:open-permission': (kind) => ['app_open_permission', { kind }],
  'app:open-external': (url) => ['app_open_url', { url }],
  'app:quit': () => ['app_quit', {}],
  'app:log': (message) => ['app_log', { message: String(message ?? '') }],
  'migration:status': () => ['migration_status', {}],
  'migration:ack': () => ['migration_ack', {}],

  // 翻译 / 词典 / 历史
  'translate:run': (request = {}) => [
    'translate_run',
    {
      text: String(request.text ?? ''),
      from: request.from ?? '',
      to: request.to ?? 'zh-Hans',
      nonce: request.nonce
    }
  ],
  'dict:lookup': (text) => ['dict_lookup', { text: String(text ?? '') }],
  'history:list': () => ['history_list', {}],
  'history:add': (entry = {}) => [
    'history_add',
    {
      source: String(entry.source ?? ''),
      target: String(entry.target ?? ''),
      from: String(entry.from ?? ''),
      to: String(entry.to ?? '')
    }
  ],
  'history:remove': (ts) => ['history_remove', { ts: Number(ts) }],
  'history:clear': () => ['history_clear', {}],

  // 朗读 / 剪贴板
  'speech:speak': (text, lang) => ['speech_speak', { text: String(text ?? ''), lang: String(lang ?? 'en') }],
  'speech:stop': () => ['speech_stop', {}],
  'clipboard:write': (text) => ['clipboard_write_text', { text: String(text ?? '') }],
  'clipboard:read': () => ['clipboard_read', {}],

  // 验证码 / 保险箱
  'auth:list': () => ['auth_list', {}],
  'auth:tick': () => ['auth_tick', {}],
  'auth:add-manual': (fields) => ['auth_add_manual', { fields }],
  'auth:add-payload': (text) => ['auth_add_payload', { text }],
  'auth:update': (id, issuer, account, remark) => ['auth_update', { id, issuer, account, remark }],
  'auth:remove': (id) => ['auth_remove', { id }],
  'auth:reorder': (ids) => ['auth_reorder', { ids }],
  'auth:paste': () => ['auth_paste', {}],
  'auth:migration': () => ['auth_migration_status', {}],

  // 密码
  'password:generate': (options, count) => ['password_generate', { options, count }],

  // 编码（Rust 侧统一实现）
  'codec:convert': (mode, direction, text, urlSafe) => ['codec_convert', { mode, direction, text, urlSafe }],

  // JSON（Rust 侧统一实现）：首个参数可以是 docId，也可以是 text 兼容入口
  'json:validate': (input) => ['json_validate', { ...docArg(input) }],
  'json:format': (input, indent, sortKeys, style) => [
    'json_format',
    { ...docArg(input), indent, sortKeys, style }
  ],
  'json:minify': (input) => ['json_minify', { ...docArg(input) }],
  'json:escape': (text) => ['json_escape', { text }],
  'json:unescape': (text) => ['json_unescape', { text }],
  'json:stats': (input) => ['json_stats', { ...docArg(input) }],
  'json:parse': (text, mode) => ['json_parse', { text, mode }],
  'json:doc-put': (text, mode) => ['json_doc_put', { text, mode }],
  'json:doc-drop': (docId) => ['json_doc_drop', { docId }],
  'json:query': (input, lang, expression) => [
    'json_query',
    { ...docArg(input), lang, expression }
  ],
  'json:repair': (input) => ['json_repair', { ...docArg(input) }],
  'json:convert': (input, to, from) => ['json_convert', { ...docArg(input), to, from }],
  'json:diff': (before, after, mode) => [
    'json_diff',
    { ...diffArg(before, 'before'), ...diffArg(after, 'after'), mode }
  ],
  'json:table': (input, limit, offset, sort, desc, filter) => [
    'json_table',
    { ...docArg(input), limit, offset, sort, desc, filter }
  ],
  'json:flatten': (input) => ['json_flatten', { ...docArg(input) }],
  'json:unflatten': (input) => ['json_unflatten', { ...docArg(input) }],
  'json:schema-validate': (input, schema) => [
    'json_schema_validate',
    { ...docArg(input), schema }
  ],
  'json:schema-infer': (input) => ['json_schema_infer', { ...docArg(input) }],
  'json:path': (nodeId, style, docId) => ['json_path', { nodeId, style, docId }],

  // 截图 / 钉图
  'capture:start': (options = {}) => ['capture_start', { mode: options?.mode }],
  'capture:meta': () => ['capture_meta', {}],
  'capture:log': (message) => ['capture_log', { message: String(message ?? '') }],
  'capture:finish': (payload = {}) => ['capture_finish', { request: payload }],
  'capture:scroll-enabled': () => ['capture_scroll_enabled', {}],
  'capture:scroll': (payload = {}) => [
    'capture_scroll',
    { rect: payload.rect, scaleFactor: payload.scaleFactor ?? 1 }
  ],
  'capture:cancel': () => ['capture_cancel', {}],
  'capture:ready': (payload = {}) => ['capture_overlay_ready', { session: payload?.session }],
  'capture:close-all-pins': () => ['capture_close_all_pins', {}]
};

/** 尚未迁移到 Rust 的通道：给出安全的降级结果，避免界面卡住。 */
const PENDING = {
  'popup:hide': () => null,
  'app:quit': () => null,
  'workspace:open-file': () => null,
  'workspace:save-file': () => null
};

const memory = { history: [] };

function normalizeError(error) {
  const message = String(error?.message || error || '未知错误');
  return new Error(message.replace(/^Error invoking remote method '[^']+': (Error: )?/, ''));
}

function createTauriApi() {
  const listeners = new Map();

  async function invoke(channel, ...args) {
    const adapter = LEGACY[channel];
    if (adapter) {
      const [command, payload] = adapter(...args);
      try {
        return await coreInvoke(command, payload);
      } catch (error) {
        throw normalizeError(error);
      }
    }
    if (channel.startsWith('popup:')) {
      try {
        return await coreInvoke(channel.replace(':', '_'), args[0] ?? {});
      } catch (error) {
        throw normalizeError(error);
      }
    }
    const pending = PENDING[channel];
    if (pending) return pending(...args);
    try {
      return await coreInvoke(channel, args[0] ?? {});
    } catch (error) {
      throw normalizeError(error);
    }
  }

  function send(channel, ...args) {
    if (channel === 'popup:hide') {
      invoke('popup_hide').catch(() => {});
      return;
    }
    if (channel === 'app:quit') {
      invoke('app_quit').catch(() => {});
      return;
    }
    // 截图相关 send 在 Phase 3 接入，这里静默忽略
    void args;
  }

  function on(channel, callback) {
    const bucket = listeners.get(channel) || new Set();
    bucket.add(callback);
    listeners.set(channel, bucket);
    let unlisten = null;
    listen(channel, (event) => callback(event.payload))
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      bucket.delete(callback);
      if (unlisten) unlisten();
    };
  }

  return {
    platform: 'darwin',
    mock: false,
    invoke,
    send,
    on,
    emit(channel, data) {
      (listeners.get(channel) || []).forEach((fn) => fn(data));
    }
  };
}

/** 浏览器预览用的 JSON 文档池（与 Rust 文档池同形，仅覆盖演示路径）。 */
const mockDocs = {};
let mockDocSeq = 0;
function mockNodes(value) {
  if (Array.isArray(value)) return 1 + value.reduce((sum, item) => sum + mockNodes(item), 0);
  if (value && typeof value === 'object') return 1 + Object.values(value).reduce((sum, item) => sum + mockNodes(item), 0);
  return 1;
}
function mockSortKeys(value) {
  if (Array.isArray(value)) return value.map(mockSortKeys);
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.keys(value).sort().map((key) => [key, mockSortKeys(value[key])]));
  }
  return value;
}
function mockJsonParse(text, mode) {
  try {
    const value = JSON.parse(text);
    const docId = `doc-${(++mockDocSeq).toString(16)}-0`;
    mockDocs[docId] = value;
    return {
      ok: true,
      value,
      mode: mode === 'auto' ? 'json' : mode,
      docId,
      stats: { ms: 1, bytes: text.length, nodes: mockNodes(value) },
      textStats: { chars: text.length, lines: text.split('\n').length, bytes: text.length }
    };
  } catch (error) {
    return { ok: false, error: { message: String(error.message || error) }, stats: { ms: 0, bytes: text.length, nodes: 0 } };
  }
}

/** 浏览器预览用 mock：只覆盖 UI 打开所需的命令。 */
function createMockApi() {
  const listeners = new Map();
  const settings = {
    theme: 'system',
    launchAtLogin: false,
    shortcuts: {
      toggle: 'CommandOrControl+Shift+T',
      selection: 'CommandOrControl+Shift+Y',
      capture: 'CommandOrControl+Shift+Z'
    },
    translate: { foreignTarget: 'en', autoCopy: false },
    password: null,
    lastTab: 'translate',
    captureSaveDir: '',
    dragPinsPopup: true
  };
  const drafts = {};
  let accounts = [];
  const demo = location.search.includes('demo');
  if (demo) {
    memory.history = [
      {
        source: 'The quick brown fox jumps over the lazy dog',
        target: '敏捷的棕色狐狸跳过了懒狗',
        from: 'en',
        to: 'zh-Hans',
        ts: Date.now() - 40e3
      }
    ];
    accounts = [
      { id: 'GitHub::A', issuer: 'GitHub', account: 'dev@example.com', algorithm: 'SHA1', digits: 6, period: 30, remark: '工作' },
      { id: '阿里云::B', issuer: '阿里云', account: 'admin', algorithm: 'SHA1', digits: 6, period: 30 }
    ];
  }

  const handlers = {
    settings_get: () => ({ settings, platform: 'darwin', version: 'dev', loginItem: false, migration: null }),
    settings_set: ({ patch }) => {
      Object.assign(settings, patch || {});
      return { settings, failed: [] };
    },
    draft_get: ({ key }) => drafts[key] || '',
    draft_set: ({ key, value }) => {
      drafts[key] = value;
    },
    popup_set_pinned: ({ pinned }) => !!pinned,
    workspace_toggle_pin: () => false,
    shortcuts_suspend: () => null,
    shortcuts_resume: () => ({ failed: [] }),
    shortcuts_validate: ({ accelerator }) => Boolean(accelerator && accelerator.includes('+')),
    app_permissions: () => ({ screen: 'granted', accessibility: false }),
    migration_status: () => null,
    migration_ack: () => null,
    app_open_url: () => null,
    app_open_permission: () => null,
    app_quit: () => null,
    app_info: () => ({ version: 'dev', platform: 'darwin' }),
    popup_drag_start: ({ x, y }) => ({ x, y, pinned: true }),
    popup_drag_move: ({ x, y }) => ({ x, y, pinned: true }),
    popup_drag_end: () => ({ x: 0, y: 0, pinned: true }),
    translate_run: async ({ text, to }) => {
      await new Promise((resolve) => setTimeout(resolve, 200));
      return { text: `[${to}] ${text}`, detected: /[\u4e00-\u9fff]/.test(text) ? 'zh-Hans' : 'en' };
    },
    dict_lookup: ({ text }) => (/^[a-z]+$/i.test(text.trim()) ? null : null),
    history_list: () => memory.history,
    history_add: ({ source, target, from, to }) => {
      memory.history = [{ source, target, from, to, ts: Date.now() }, ...memory.history].slice(0, 50);
      return memory.history;
    },
    history_remove: ({ ts }) => (memory.history = memory.history.filter((h) => h.ts !== ts)),
    history_clear: () => (memory.history = []),
    clipboard_write_text: async ({ text }) => {
      try {
        await navigator.clipboard.writeText(text);
        return true;
      } catch {
        return false;
      }
    },
    clipboard_read: async () => ({ text: (await navigator.clipboard?.readText?.()) || '', image: null }),
    speech_speak: async ({ text }) => {
      speechSynthesis?.cancel();
      speechSynthesis?.speak(new SpeechSynthesisUtterance(text));
      return null;
    },
    speech_stop: () => null,
    auth_list: () => ({ accounts, migrated: false }),
    auth_tick: () => ({
      codes: accounts.map((account) => ({ id: account.id, code: '123456', remaining: 30, period: 30 }))
    }),
    auth_add_manual: () => ({ accounts }),
    auth_add_payload: () => ({ accounts, imported: 0 }),
    auth_update: () => ({ accounts }),
    auth_remove: ({ id }) => {
      accounts = accounts.filter((account) => account.id !== id);
      return { accounts };
    },
    auth_reorder: ({ ids }) => {
      accounts = [...accounts].sort((a, b) => ids.indexOf(a.id) - ids.indexOf(b.id));
      return { accounts };
    },
    auth_paste: () => ({ accounts, imported: 0 }),
    auth_migration_status: () => ({ legacyVault: false, encryptedVault: false }),
    capture_start: () => ({ ok: true }),
    capture_finish: () => ({ ok: true }),
    capture_cancel: () => null,
    capture_overlay_ready: () => null,
    capture_close_all_pins: () => null,
    pin_ready: () => null,
    pin_move: () => null,
    pin_close: () => null,
    password_generate: () => ({
      password: 'dev-Password-123',
      candidates: ['dev-Password-456', 'dev-Password-789'],
      strength: { bits: 80, level: 3, label: '强' }
    }),
    json_parse: ({ text = '', mode = 'auto' }) => mockJsonParse(text, mode),
    json_doc_put: ({ text = '', mode = 'auto' }) => {
      const parsed = mockJsonParse(text, mode);
      return parsed.ok
        ? { ok: true, docId: parsed.docId, mode: parsed.mode, stats: parsed.stats }
        : parsed;
    },
    json_doc_drop: ({ docId }) => ({ ok: true, removed: Boolean(mockDocs[docId]) }),
    json_query: ({ docId, text = '', lang, expression }) => {
      const value = mockDocs[docId] || JSON.parse(text);
      if (lang === 'jq' && expression === '.') {
        return { ok: true, value, count: 1, stats: { ms: 1, bytes: text.length, nodes: mockNodes(value) } };
      }
      return { ok: false, error: { message: '浏览器预览仅支持 jq "." 示例' }, stats: { ms: 0, bytes: text.length, nodes: mockNodes(value) } };
    },
    json_format: ({ docId, text = '', indent = '2', sortKeys = false, style = 'pretty' }) => {
      const value = mockDocs[docId] ?? JSON.parse(text);
      const sorted = sortKeys ? mockSortKeys(value) : value;
      const output = style === 'smart' ? JSON.stringify(sorted) : JSON.stringify(sorted, null, Number(indent) || 2);
      return { ok: true, text: output, style, stats: { ms: 1, bytes: output.length, nodes: mockNodes(sorted) } };
    },
    json_table: () => ({ ok: false, error: { message: '浏览器预览不支持表格' }, stats: { ms: 0, bytes: 0, nodes: 0 } }),
    json_diff: () => ({ ok: true, entries: [], count: 0, stats: { ms: 0, bytes: 0, nodes: 0 } }),
    json_path: ({ nodeId, style = 'jsonpath' }) => ({
      ok: true,
      path: style === 'jq' ? nodeId.replace(/^\$/, '').replace(/\./g, '.') || '.' : nodeId,
      style,
      stats: { ms: 0, bytes: 0, nodes: 0 }
    })
  };

  return {
    platform: 'darwin',
    mock: true,
    async invoke(channel, ...args) {
      if (LEGACY[channel]) {
        const [command, payload] = LEGACY[channel](...args);
        const handler = handlers[command];
        return handler ? handler(payload) : undefined;
      }
      if (PENDING[channel]) return PENDING[channel](...args);
      const command = channel.replace(':', '_');
      const handler = handlers[command];
      if (handler) return handler(args[0] ?? {});
      return undefined;
    },
    send() {},
    on(channel, callback) {
      const bucket = listeners.get(channel) || new Set();
      bucket.add(callback);
      listeners.set(channel, bucket);
      return () => bucket.delete(callback);
    },
    emit(channel, data) {
      (listeners.get(channel) || []).forEach((fn) => fn(data));
    }
  };
}

export const api = isTauri ? createTauriApi() : createMockApi();