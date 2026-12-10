// 弹窗 JSON 视图：校验/格式化/压缩/转义全部走 Rust，复杂处理一键转到工作台。
import { api } from '../ui/api.js';
import { $, debounce, copyText, toast, enableTabIndent } from '../ui/dom.js';

function formatBytes(bytes) {
  if (!bytes) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB'];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${Math.round(value * 10) / 10} ${units[index]}`;
}

export function initJson() {
  const ta = $('#jsonText');
  const stateEl = $('#jsonState');
  const stats = $('#jsonStats');
  let errorPos = null;
  enableTabIndent(ta);

  function setText(text) {
    // 使用 execCommand 以保留撤销栈（⌘Z 可撤回格式化）
    ta.focus();
    ta.select();
    if (!document.execCommand('insertText', false, text)) ta.value = text;
    ta.setSelectionRange(0, 0);
    ta.scrollTop = 0;
    refresh();
  }

  function setState(kind, msg) {
    stateEl.className = `state${kind ? ` ${kind}` : ''}`;
    stateEl.textContent = msg || '';
    stateEl.title = msg || '';
  }

  const refresh = debounce(async () => {
    const text = ta.value;
    errorPos = null;
    if (!text.trim()) {
      stats.textContent = '';
      return setState('', '');
    }
    if (text.length > 3_000_000) return setState('', '内容较大，建议在工作台中处理');
    try {
      const [metrics, validation] = await Promise.all([
        api.invoke('json:stats', text),
        api.invoke('json:validate', text)
      ]);
      stats.textContent = metrics?.chars ? `${metrics.lines} 行 · ${formatBytes(metrics.bytes)}` : '';
      if (validation?.ok) {
        setState('ok', '有效 JSON');
      } else {
        errorPos = validation?.error || null;
        const where = errorPos?.line ? `第 ${errorPos.line} 行 ${errorPos.column} 列：` : '';
        setState('err', `${where}${errorPos?.message || '无效 JSON'}`);
      }
    } catch (error) {
      setState('err', String(error.message || error));
    }
  }, 160);
  const saveDraft = debounce(() => api.invoke('draft:set', 'popup-json', ta.value), 600);

  ta.addEventListener('input', () => {
    refresh();
    saveDraft();
  });
  stateEl.addEventListener('click', () => {
    if (!errorPos?.line) return;
    const lines = ta.value.split('\n');
    let index = 0;
    for (let i = 0; i < errorPos.line - 1; i += 1) index += lines[i].length + 1;
    index += (errorPos.column || 1) - 1;
    ta.focus();
    ta.setSelectionRange(index, index + 1);
  });

  async function format() {
    if (!ta.value.trim()) return toast('请先输入 JSON', 'error');
    try {
      const result = await api.invoke('json:format', ta.value, '2', false);
      if (!result?.text) return toast(result?.error?.message || '格式化失败', 'error');
      setText(result.text);
      if (result.loose) toast('不是标准 JSON，已按结构排版');
      else if (result.unwrapped) toast(`已自动去除 ${result.unwrapped} 层转义`);
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  }

  $('#jsonFormat').addEventListener('click', format);
  $('#jsonMinify').addEventListener('click', async () => {
    if (!ta.value.trim()) return toast('请先输入 JSON', 'error');
    try {
      const result = await api.invoke('json:minify', ta.value);
      if (result?.ok) setText(result.text);
      else toast(result?.error?.message || '压缩失败', 'error');
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });
  $('#jsonEscape').addEventListener('click', async () => {
    if (!ta.value) return;
    try {
      const text = await api.invoke('json:escape', ta.value);
      setText(text);
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });
  $('#jsonUnescape').addEventListener('click', async () => {
    if (!ta.value) return;
    try {
      const result = await api.invoke('json:unescape', ta.value);
      if (result?.ok) setText(result.text);
      else toast(result?.error?.message || '去转义失败', 'error');
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });
  $('#jsonRepair').addEventListener('click', async () => {
    if (!ta.value.trim()) return toast('请先输入 JSON', 'error');
    try {
      const result = await api.invoke('json:repair', ta.value);
      if (!result?.ok) return toast(result?.error?.message || '修复失败', 'error');
      setText(result.text);
      toast(result.changed ? '已修复常见语法问题' : '内容本身就是合法 JSON');
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });

  async function unicodeConvert(direction) {
    if (!ta.value) return undefined;
    try {
      const result = await api.invoke('codec:convert', 'unicode', direction, ta.value, false);
      if (!result?.ok) return toast(result?.error?.message || 'Unicode 转换失败', 'error');
      setText(result.text);
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  }
  $('#jsonUnicodeEnc').addEventListener('click', () => unicodeConvert('encode'));
  $('#jsonUnicodeDec').addEventListener('click', () => unicodeConvert('decode'));

  $('#jsonXml').addEventListener('click', async () => {
    const text = ta.value.trim();
    if (!text) return toast('请先输入内容', 'error');
    const toJson = text.startsWith('<');
    try {
      const result = await api.invoke('json:convert', text, toJson ? 'json' : 'xml', toJson ? 'auto' : 'json');
      if (!result?.ok) return toast(result?.error?.message || '转换失败', 'error');
      setText(result.text);
      toast(toJson ? '已转换为 JSON' : '已转换为 XML');
    } catch (error) {
      toast(String(error.message || error), 'error');
    }
    return undefined;
  });

  $('#jsonCopy').addEventListener('click', () => copyText(ta.value));
  $('#jsonClear').addEventListener('click', () => setText(''));
  $('#jsonOpen').addEventListener('click', () => api.invoke('workspace:open', { tool: 'json', text: ta.value }));

  ta.addEventListener('keydown', (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
      event.preventDefault();
      format();
    }
  });
  // 粘贴后若内容就是 JSON，自动格式化
  ta.addEventListener('paste', () => {
    setTimeout(async () => {
      const text = ta.value.trim();
      if (!text || text.length >= 2_000_000 || text.includes('\n')) return;
      try {
        const validation = await api.invoke('json:validate', text);
        if (validation?.ok) format();
      } catch {
        // 忽略：粘贴内容不是 JSON 时保持原样
      }
    }, 0);
  });

  api.invoke('draft:get', 'popup-json').then((value) => {
    if (value && !ta.value) {
      ta.value = value;
      refresh();
    }
  });

  return {
    focus: () => ta.focus(),
    onReveal(msg) {
      if (typeof msg.text === 'string' && msg.text) {
        ta.value = msg.text;
        refresh();
      }
    }
  };
}