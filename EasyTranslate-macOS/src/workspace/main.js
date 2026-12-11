// 工作台：JSON 编辑器 + 树视图，编码转换
import { api } from '../ui/api.js';
import { $, $$, debounce, toast, copyText } from '../ui/dom.js';
import { hydrateIcons } from '../ui/icons.js';
import { formatBytes, SAMPLE_JSON } from '../core/json.js';
import { createEditor } from './editor.js';
import { createTree } from './tree.js';
import { createJsonTools } from './json-tools.js';

hydrateIcons();
if (api.mock || api.platform !== 'darwin') document.body.classList.add('no-vibrancy');

/* ================= 工具切换 ================= */
function switchTool(tool) {
  $$('#toolSeg button').forEach((b) => b.classList.toggle('on', b.dataset.tool === tool));
  $$('.tool').forEach((s) => s.classList.toggle('on', s.id === `tool-${tool}`));
  if (tool === 'json') editor.focus();
  else $('#cIn').focus();
}
$('#toolSeg').addEventListener('click', (e) => e.target.dataset.tool && switchTool(e.target.dataset.tool));
$('#pinBtn').addEventListener('click', async () => {
  const on = await api.invoke('workspace:toggle-pin');
  $('#pinBtn').classList.toggle('on', !!on);
  toast(on ? '窗口已置顶' : '已取消置顶');
});

/* ================= JSON ================= */
const stateEl = $('#state');
const pathEl = $('#path');
let lastError = null;
let indent = '2';

const tree = createTree($('#tree'), {
  onSelect(node) {
    pathEl.textContent = node.path;
  }
});

const editor = createEditor($('#editor'), {
  onChange: () => {
    refresh();
    saveDraft();
  },
  onCursor: ({ line, col }) => ($('#cursor').textContent = `行 ${line}，列 ${col}`)
});

function setState(kind, text) {
  stateEl.className = 'state' + (kind ? ' ' + kind : '');
  stateEl.textContent = text;
  stateEl.title = text;
}

const MODE_LABEL = { json: '有效 JSON', jsonc: '有效 JSONC', json5: '有效 JSON5', jsonl: '有效 JSONL' };
let refreshSeq = 0;

const refresh = debounce(async () => {
  const text = editor.value;
  const seq = ++refreshSeq;
  lastError = null;
  if (!text.trim()) {
    $('#stats').textContent = '';
    setState('', '');
    tree.showEmpty();
    return;
  }
  try {
    const [parsed, stats] = await Promise.all([
      api.invoke('json:parse', text),
      api.invoke('json:stats', text)
    ]);
    if (seq !== refreshSeq) return;
    if (stats?.chars) {
      $('#stats').textContent = `${stats.chars.toLocaleString()} 字符 · ${stats.lines.toLocaleString()} 行 · ${formatBytes(stats.bytes)}`;
    }
    if (parsed?.ok) {
      setState('ok', MODE_LABEL[parsed.mode] || '有效 JSON');
      tree.render(parsed.value);
      const query = $('#treeSearch').value;
      if (query) updateSearch();
    } else {
      lastError = parsed?.error || null;
      const where = lastError?.line ? `第 ${lastError.line} 行 ${lastError.column} 列：` : '';
      const message = `${where}${lastError?.message || '无法解析'}`;
      setState('err', message);
      tree.showError(message);
    }
  } catch (error) {
    if (seq !== refreshSeq) return;
    const message = String(error.message || error);
    setState('err', message);
    tree.showError(message);
  }
}, 200);

const saveDraft = debounce(() => api.invoke('draft:set', 'workspace-json', editor.value), 800);

const jsonTools = createJsonTools({
  getText: () => editor.value,
  replaceText: (text) => editor.setValue(text)
});

async function applyAsync(transform) {
  const text = editor.value;
  if (!text.trim()) {
    toast('请先输入内容', 'error');
    return;
  }
  try {
    const output = await transform(text);
    if (output != null) editor.setValue(output);
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
}

async function applyToSelection(transform) {
  const selection = editor.selection();
  try {
    if (selection) {
      const output = await transform(selection.text);
      if (output != null) editor.replaceRange(selection.from, selection.to, output);
    } else {
      await applyAsync(transform);
    }
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
}

async function doFormat() {
  const text = editor.value;
  if (!text.trim()) return toast('请先输入内容', 'error');
  try {
    const result = await api.invoke('json:format', text, indent, false);
    if (!result?.text) return toast(result?.error?.message || '格式化失败', 'error');
    editor.setValue(result.text);
    if (result.loose) toast('不是标准 JSON，已按结构排版');
    else if (result.unwrapped) toast(`已自动去除 ${result.unwrapped} 层转义`);
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
  return undefined;
}

async function doMinify() {
  const text = editor.value;
  if (!text.trim()) return toast('请先输入内容', 'error');
  try {
    const result = await api.invoke('json:minify', text);
    if (result?.ok) editor.setValue(result.text);
    else toast(result?.error?.message || '压缩失败', 'error');
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
  return undefined;
}

async function doSort() {
  const text = editor.value;
  if (!text.trim()) return toast('请先输入内容', 'error');
  try {
    const result = await api.invoke('json:format', text, indent, true);
    if (!result?.text) return toast(result?.error?.message || '排序失败', 'error');
    editor.setValue(result.text);
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
  return undefined;
}

$('#fmt').addEventListener('click', doFormat);
$('#min').addEventListener('click', doMinify);
$('#sort').addEventListener('click', doSort);
$('#esc').addEventListener('click', () =>
  applyToSelection(async (text) => api.invoke('json:escape', text))
);
$('#unesc').addEventListener('click', () =>
  applyToSelection(async (text) => {
    const result = await api.invoke('json:unescape', text);
    if (!result?.ok) throw new Error(result?.error?.message || '去转义失败');
    return result.text;
  })
);
$('#toU').addEventListener('click', () =>
  applyToSelection(async (text) => {
    const result = await api.invoke('codec:convert', 'unicode', 'encode', text, false);
    if (!result?.ok) throw new Error(result?.error?.message || '转义失败');
    return result.text;
  })
);
$('#fromU').addEventListener('click', () =>
  applyToSelection(async (text) => {
    const result = await api.invoke('codec:convert', 'unicode', 'decode', text, false);
    if (!result?.ok) throw new Error(result?.error?.message || '反转义失败');
    return result.text;
  })
);
$('#repair').addEventListener('click', async () => {
  const text = editor.value;
  if (!text.trim()) return toast('请先输入内容', 'error');
  try {
    const result = await api.invoke('json:repair', text);
    if (!result?.ok) return toast(result?.error?.message || '修复失败', 'error');
    editor.setValue(result.text);
    toast(result.changed ? '已修复常见语法问题' : '内容本身就是合法 JSON');
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
  return undefined;
});

$('#xml').addEventListener('click', async () => {
  const text = editor.value.trim();
  if (!text) return toast('请先输入内容', 'error');
  const toJson = text.startsWith('<');
  try {
    const result = await api.invoke('json:convert', text, toJson ? 'json' : 'xml', toJson ? 'auto' : 'json');
    if (!result?.ok) return toast(result?.error?.message || '转换失败', 'error');
    editor.setValue(result.text);
    toast(toJson ? '已转换为 JSON' : '已转换为 XML');
  } catch (error) {
    toast(error.message || String(error), 'error');
  }
  return undefined;
});

$('#indent').addEventListener('change', (e) => {
  indent = e.target.value;
  editor.setIndent(indent);
});
$('#copyAll').addEventListener('click', () => copyText(editor.value));
$('#sample').addEventListener('click', () => editor.setValue(SAMPLE_JSON));
$('#clear').addEventListener('click', () => editor.setValue(''));
$('#download').addEventListener('click', saveFile);
$('#openFile').addEventListener('click', () => $('#fileInput').click());
$('#fileInput').addEventListener('change', async (e) => {
  const f = e.target.files?.[0];
  if (!f) return;
  if (f.size > 50 * 1024 * 1024) return toast('文件过大（超过 50 MB）', 'error');
  editor.setValue(await f.text());
  e.target.value = '';
  toast(`已打开 ${f.name}`);
});
stateEl.addEventListener('click', () => lastError?.line && editor.goto(lastError.line, lastError.column));
pathEl.addEventListener('click', () => pathEl.textContent && copyText(pathEl.textContent, '路径已复制'));

function saveFile() {
  const text = editor.value;
  if (!text) return toast('没有内容', 'error');
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
  a.download = 'data.json';
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 2000);
}

/* 拖入文件 */
document.addEventListener('dragover', (e) => e.preventDefault());
document.addEventListener('drop', async (e) => {
  e.preventDefault();
  const f = e.dataTransfer?.files?.[0];
  if (f) {
    editor.setValue(await f.text());
    switchTool('json');
  }
});

/* 树：层级 / 搜索 */
$('#levelSeg').addEventListener('click', (e) => {
  const lv = Number(e.target.dataset.level);
  if (lv) tree.expandLevel(lv);
});
function updateSearch() {
  const n = tree.search($('#treeSearch').value);
  $('#treeCount').textContent = $('#treeSearch').value ? (n ? `${n} 个结果` : '无结果') : '';
  if (n) showStep(tree.step(1));
}
function showStep(r) {
  if (r.total) $('#treeCount').textContent = `${r.index}/${r.total}`;
}
$('#treeSearch').addEventListener('input', debounce(updateSearch, 200));
$('#treeSearch').addEventListener('keydown', (e) => {
  if (e.key === 'Enter') showStep(tree.step(e.shiftKey ? -1 : 1));
  if (e.key === 'Escape') {
    e.target.value = '';
    updateSearch();
  }
});
$('#treePrev').addEventListener('click', () => showStep(tree.step(-1)));
$('#treeNext').addEventListener('click', () => showStep(tree.step(1)));

/* 分栏拖拽 */
(() => {
  const sp = $('#splitter');
  const left = $('#editorPane');
  sp.addEventListener('pointerdown', (e) => {
    sp.setPointerCapture(e.pointerId);
    sp.classList.add('drag');
    const total = $('#panes').clientWidth;
    const move = (ev) => {
      const pct = Math.min(80, Math.max(20, ((ev.clientX - $('#panes').getBoundingClientRect().left) / total) * 100));
      left.style.flexBasis = pct + '%';
    };
    const up = () => {
      sp.classList.remove('drag');
      sp.removeEventListener('pointermove', move);
      sp.removeEventListener('pointerup', up);
    };
    sp.addEventListener('pointermove', move);
    sp.addEventListener('pointerup', up);
  });
})();

/* ================= 编码（Rust） ================= */
let cMode = 'base64';
let cDir = 0;
let convertSeq = 0;

async function convert() {
  const text = $('#cIn').value;
  const out = $('#cOut');
  const seq = ++convertSeq;
  $('#cInStat').textContent = text ? `${text.length} 字符` : '';
  out.classList.remove('error');
  if (!text) {
    out.value = '';
    return;
  }
  try {
    const result = await api.invoke(
      'codec:convert',
      cMode,
      cDir ? 'decode' : 'encode',
      text,
      $('#cSafe').checked
    );
    if (seq !== convertSeq) return;
    if (!result?.ok) throw new Error(result?.error?.message || '转换失败');
    out.value = result.text;
  } catch (error) {
    if (seq !== convertSeq) return;
    out.value = error.message || String(error);
    out.classList.add('error');
  }
}
$('#cMode').addEventListener('click', (e) => {
  if (!e.target.dataset.mode) return;
  cMode = e.target.dataset.mode;
  $$('#cMode button').forEach((b) => b.classList.toggle('on', b === e.target));
  $('#cSafeWrap').classList.toggle('hidden', cMode !== 'base64');
  convert();
});
$('#cDir').addEventListener('click', (e) => {
  if (!e.target.dataset.dir) return;
  cDir = e.target.dataset.dir === 'encode' ? 0 : 1;
  $$('#cDir button').forEach((b) => b.classList.toggle('on', b === e.target));
  convert();
});
$('#cSafe').addEventListener('change', convert);
$('#cIn').addEventListener('input', debounce(convert, 60));
$('#cCopy').addEventListener('click', () => !$('#cOut').classList.contains('error') && copyText($('#cOut').value));
$('#cSwap').addEventListener('click', () => {
  if ($('#cOut').classList.contains('error')) return;
  $('#cIn').value = $('#cOut').value;
  $(`#cDir button[data-dir="${cDir ? 'encode' : 'decode'}"]`).click();
});

/* ================= 快捷键 ================= */
document.addEventListener('keydown', (e) => {
  const mod = e.metaKey || e.ctrlKey;
  if (!mod) return;
  const k = e.key.toLowerCase();
  if (k === 's') {
    e.preventDefault();
    saveFile();
  } else if (k === 'o') {
    e.preventDefault();
    $('#fileInput').click();
  } else if (e.shiftKey && k === 'f') {
    e.preventDefault();
    doFormat();
  } else if (e.shiftKey && k === 'm') {
    e.preventDefault();
    doMinify();
  } else if (k === '1' || k === '2') {
    e.preventDefault();
    switchTool(k === '1' ? 'json' : 'codec');
  }
});

/* ================= 外部打开 ================= */
api.on('workspace:open', (msg = {}) => {
  switchTool(msg.tool === 'codec' ? 'codec' : 'json');
  if (msg.panel) jsonTools.open(msg.panel, { query: msg.query });
  if (typeof msg.text === 'string' && msg.text.trim()) {
    if (msg.tool === 'codec') {
      $('#cIn').value = msg.text;
      convert();
    } else {
      api
        .invoke('json:format', msg.text, indent, false)
        .then((result) => editor.setValue(result?.text || msg.text))
        .catch(() => editor.setValue(msg.text));
    }
  }
});

function applyOpen(payload = {}) {
  if (typeof payload.text === 'string' && payload.text.trim() && !editor.value) {
    api
      .invoke('json:format', payload.text, indent, false)
      .then((result) => editor.setValue(result?.text || payload.text))
      .catch(() => editor.setValue(payload.text));
  }
  if (payload.panel) jsonTools.open(payload.panel, { query: payload.query });
}

api.invoke('draft:get', 'workspace-json').then(async (value) => {
  if (value && !editor.value) {
    editor.setValue(value);
    return;
  }
  const pending = await api.invoke('workspace:meta').catch(() => null);
  applyOpen(pending || {});
  refresh();
});

/* 顶部标题栏 / 工具条空白处可拖动窗口（JSON 大窗口） */
const DRAG_INTERACTIVE =
  'button, a, input, select, textarea, [contenteditable], [data-no-drag], .seg';
let windowDrag = null;
let dragPending = false;
document.addEventListener('pointerdown', async (event) => {
  if (event.button !== 0) return;
  const surface = event.target.closest?.('[data-drag-surface]');
  if (!surface || event.target.closest(DRAG_INTERACTIVE)) return;
  try {
    const start = await api.invoke('window_drag_start');
    windowDrag = { x: event.screenX, y: event.screenY, window: start };
  } catch {
    windowDrag = null;
  }
});
document.addEventListener('pointermove', (event) => {
  if (!windowDrag || dragPending) return;
  const dx = event.screenX - windowDrag.x;
  const dy = event.screenY - windowDrag.y;
  if (!dx && !dy) return;
  dragPending = true;
  requestAnimationFrame(() => {
    api
      .invoke('window_drag_move', { x: windowDrag.window.x + dx, y: windowDrag.window.y + dy })
      .catch(() => {})
      .finally(() => {
        dragPending = false;
      });
  });
});
document.addEventListener('pointerup', () => {
  windowDrag = null;
});
