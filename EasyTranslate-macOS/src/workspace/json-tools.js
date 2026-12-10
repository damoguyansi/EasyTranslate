// JSON 工具面板：查询 / 校验 / 对比 / 转换 / 表格（全部调用 Rust 命令）。
import { api } from '../ui/api.js';
import { $, $$, esc, toast, copyText } from '../ui/dom.js';

const TITLES = {
  query: '查询（JSONPath / JMESPath）',
  schema: 'Schema 校验与推断',
  diff: '结构对比',
  convert: '格式转换（YAML / TOML / CSV）',
  table: '表格视图'
};

export function createJsonTools({ getText, replaceText }) {
  const panel = $('#jsonPanel');
  const titleEl = $('#panelTitle');
  const body = $('#panelBody');
  let current = '';

  function open(kind, options = {}) {
    if (!TITLES[kind]) return;
    current = kind;
    titleEl.textContent = TITLES[kind];
    panel.hidden = false;
    $$('#jsonTools button').forEach((button) => button.classList.toggle('on', button.dataset.panel === kind));
    render();
    if (kind === 'query' && options.query) {
      const input = $('#qExpr');
      if (input) {
        input.value = options.query;
        $('#qRun').click();
      }
    }
  }

  function close() {
    current = '';
    panel.hidden = true;
    body.innerHTML = '';
    $$('#jsonTools button').forEach((button) => button.classList.remove('on'));
  }

  function render() {
    switch (current) {
      case 'query':
        renderQuery();
        break;
      case 'schema':
        renderSchema();
        break;
      case 'diff':
        renderDiff();
        break;
      case 'convert':
        renderConvert();
        break;
      case 'table':
        renderTable();
        break;
      default:
        break;
    }
  }

  function text() {
    return (getText() || '').trim();
  }

  function requireText() {
    if (text()) return true;
    toast('请先输入 JSON', 'error');
    return false;
  }

  /* ---------- 查询 ---------- */
  function renderQuery() {
    body.innerHTML = `
      <div class="panel-row">
        <select class="field compact" id="qLang" style="flex:none;width:130px">
          <option value="jsonpath">JSONPath</option>
          <option value="jmespath">JMESPath</option>
          <option value="jq">jq</option>
        </select>
        <input class="field mono" id="qExpr" placeholder="$.items[?(@.price < 10)] / items[*].id / .items[] | select(.price < 10)" />
        <button class="btn primary sm" id="qRun">运行</button>
        <button class="btn sm" id="qCopy">复制结果</button>
        <button class="btn sm" id="qReplace">用结果替换</button>
      </div>
      <div class="panel-meta" id="qMeta"></div>
      <pre class="panel-result" id="qOut">输入表达式后运行，例如 $.store.book[*].title</pre>`;
    const run = async () => {
      if (!requireText()) return;
      const expression = $('#qExpr').value.trim();
      if (!expression) return toast('请输入查询表达式', 'error');
      try {
        const result = await api.invoke('json:query', text(), $('#qLang').value, expression);
        if (!result?.ok) return toast(result?.error?.message || '查询失败', 'error');
        const pretty = JSON.stringify(result.value, null, 2);
        $('#qOut').textContent = pretty;
        $('#qMeta').textContent = `命中 ${result.count} 项`;
        $('#qOut').dataset.value = pretty;
        return undefined;
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
      return undefined;
    };
    $('#qRun').addEventListener('click', run);
    $('#qExpr').addEventListener('keydown', (event) => {
      if (event.key === 'Enter') run();
    });
    $('#qCopy').addEventListener('click', () => copyText($('#qOut').dataset.value || $('#qOut').textContent));
    $('#qReplace').addEventListener('click', () => {
      const value = $('#qOut').dataset.value;
      if (!value) return toast('还没有查询结果', 'error');
      replaceText(value);
      toast('已用查询结果替换文档');
    });
    $('#qExpr').focus();
  }

  /* ---------- Schema ---------- */
  function renderSchema() {
    body.innerHTML = `
      <div class="panel-row">
        <button class="btn primary sm" id="sCheck">校验</button>
        <button class="btn sm" id="sInfer">从文档推断</button>
        <button class="btn sm" id="sUse" disabled>用推断结果</button>
        <span class="grow"></span>
        <span class="panel-meta" id="sMeta"></span>
      </div>
      <textarea class="panel-textarea mono" id="sSchema" placeholder="粘贴 JSON Schema（draft 2020-12），或点「从文档推断」"></textarea>
      <div class="panel-issues" id="sIssues"></div>`;
    $('#sCheck').addEventListener('click', async () => {
      if (!requireText()) return;
      const schema = $('#sSchema').value.trim();
      if (!schema) return toast('请先粘贴或推断 Schema', 'error');
      try {
        const result = await api.invoke('json:schema-validate', text(), schema);
        if (!result?.ok && !Array.isArray(result?.issues)) {
          return toast(result?.error?.message || '校验失败', 'error');
        }
        const issues = result.issues || [];
        $('#sMeta').textContent = issues.length ? `${issues.length} 处不符合` : '通过校验';
        $('#sIssues').innerHTML = issues.length
          ? issues
              .slice(0, 200)
              .map(
                (issue) =>
                  `<div class="panel-issue error"><span class="p" data-path="${esc(issue.path)}">${esc(issue.path || '$')}</span><span>${esc(issue.message)}</span></div>`
              )
              .join('')
          : '<div class="panel-empty">文档符合该 Schema</div>';
        return undefined;
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
      return undefined;
    });
    $('#sInfer').addEventListener('click', async () => {
      if (!requireText()) return;
      try {
        const result = await api.invoke('json:schema-infer', text());
        if (!result?.ok) return toast(result?.error?.message || '推断失败', 'error');
        $('#sSchema').value = JSON.stringify(result.schema, null, 2);
        $('#sUse').disabled = false;
        $('#sMeta').textContent = '已推断';
        return undefined;
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
      return undefined;
    });
    $('#sUse').addEventListener('click', () => {
      const schema = $('#sSchema').value.trim();
      if (!schema) return;
      replaceText(schema);
      toast('已用推断的 Schema 替换文档');
    });
  }

  /* ---------- 对比 ---------- */
  function renderDiff() {
    body.innerHTML = `
      <div class="panel-row">
        <button class="btn primary sm" id="dRun">对比</button>
        <span class="grow"></span>
        <span class="panel-meta" id="dMeta"></span>
      </div>
      <textarea class="panel-textarea mono" id="dOther" placeholder="粘贴另一份 JSON（对比基准：左侧编辑器）"></textarea>
      <div class="panel-issues" id="dOut"></div>`;
    $('#dRun').addEventListener('click', async () => {
      if (!requireText()) return;
      const other = $('#dOther').value.trim();
      if (!other) return toast('请粘贴要对比的文档', 'error');
      try {
        const result = await api.invoke('json:diff', text(), other);
        if (!result?.ok) return toast(result?.error?.message || '对比失败', 'error');
        const entries = result.entries || [];
        $('#dMeta').textContent = entries.length ? `${entries.length} 处差异` : '两份文档一致';
        $('#dOut').innerHTML = entries.length
          ? entries
              .slice(0, 500)
              .map((entry) => {
                const detail =
                  entry.kind === 'changed'
                    ? `${JSON.stringify(entry.before)} → ${JSON.stringify(entry.after)}`
                    : JSON.stringify(entry.before ?? entry.after);
                return `<div class="panel-issue"><span class="p" data-path="${esc(entry.path)}">${esc(entry.path)}</span><span><span class="kind ${entry.kind}">${entry.kind}</span> ${esc(detail)}</span></div>`;
              })
              .join('')
          : '<div class="panel-empty">没有差异</div>';
        return undefined;
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
      return undefined;
    });
    $('#dOther').focus();
  }

  /* ---------- 转换 ---------- */
  function renderConvert() {
    body.innerHTML = `
      <div class="panel-row">
        <select class="field compact" id="cTo" style="flex:none;width:150px">
          <option value="yaml">JSON → YAML</option>
          <option value="toml">JSON → TOML</option>
          <option value="csv">JSON → CSV</option>
          <option value="xml">JSON → XML</option>
          <option value="json">YAML/TOML/CSV/XML → JSON</option>
        </select>
        <button class="btn primary sm" id="cRun">转换</button>
        <button class="btn sm" id="cCopy">复制</button>
        <button class="btn sm" id="cReplace">用结果替换</button>
        <span class="grow"></span>
        <span class="panel-meta" id="cMeta"></span>
      </div>
      <pre class="panel-result" id="cOut">选择目标格式后转换</pre>`;
    $('#cRun').addEventListener('click', async () => {
      if (!text()) return toast('请先输入内容', 'error');
      const to = $('#cTo').value;
      const from = to === 'json' ? 'auto' : 'json';
      try {
        const result = await api.invoke('json:convert', text(), to, from);
        if (!result?.ok) return toast(result?.error?.message || '转换失败', 'error');
        $('#cOut').textContent = result.text;
        $('#cOut').dataset.value = result.text;
        $('#cMeta').textContent = `${result.from} → ${result.to}`;
        return undefined;
      } catch (error) {
        toast(String(error.message || error), 'error');
      }
      return undefined;
    });
    $('#cCopy').addEventListener('click', () => copyText($('#cOut').dataset.value || ''));
    $('#cReplace').addEventListener('click', () => {
      const value = $('#cOut').dataset.value;
      if (!value) return toast('还没有转换结果', 'error');
      replaceText(value);
      toast('已替换文档');
    });
  }

  /* ---------- 表格 ---------- */
  async function renderTable() {
    body.innerHTML = `<div class="panel-empty">正在生成表格…</div>`;
    if (!text()) {
      body.innerHTML = '<div class="panel-empty">请先输入 JSON</div>';
      return;
    }
    try {
      const result = await api.invoke('json:table', text(), 500, 0);
      if (!result?.ok) {
        body.innerHTML = `<div class="panel-empty">${esc(result?.error?.message || '无法生成表格')}</div>`;
        return;
      }
      const table = result.table;
      const head = table.columns.map((column) => `<th>${esc(column)}</th>`).join('');
      const rows = table.rows
        .map(
          (row) =>
            `<tr>${row
              .map((cell) => {
                if (cell === null || cell === undefined) return '<td class="null">null</td>';
                if (typeof cell === 'object') return `<td>${esc(JSON.stringify(cell))}</td>`;
                return `<td>${esc(String(cell))}</td>`;
              })
              .join('')}</tr>`
        )
        .join('');
      body.innerHTML = `
        <div class="panel-meta">共 ${table.total} 行，显示前 ${table.rows.length} 行</div>
        <div class="panel-table-wrap"><table class="panel-table"><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table></div>`;
    } catch (error) {
      body.innerHTML = `<div class="panel-empty">${esc(String(error.message || error))}</div>`;
    }
  }

  $('#jsonTools').addEventListener('click', (event) => {
    const button = event.target.closest('button[data-panel]');
    if (!button) return;
    const kind = button.dataset.panel;
    if (current === kind) close();
    else open(kind);
  });
  $('#panelClose').addEventListener('click', close);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && current) {
      event.preventDefault();
      close();
    }
  });
  body.addEventListener('click', (event) => {
    const path = event.target.closest('.p[data-path]');
    if (path) copyText(path.dataset.path, '路径已复制');
  });

  return { open, close, isOpen: () => Boolean(current) };
}