// JSON 工具面板：查询 / 校验 / 对比 / 转换 / 表格（全部调用 Rust 命令）。
// 每个面板都显示状态与 stats{ms,bytes,nodes}；工具命令只传 docId，避免大文本反复过 IPC。
import { api } from '../ui/api.js';
import { $, $$, esc, toast, copyText, debounce } from '../ui/dom.js';
import { formatBytes } from '../core/json.js';

const TITLES = {
  query: '查询（JSONPath / JMESPath / jq）',
  schema: 'Schema 校验与推断',
  diff: '结构对比',
  convert: '格式转换（YAML / TOML / CSV / XML）',
  table: '表格视图'
};

function statsLabel(stats) {
  if (!stats) return '';
  return `${stats.ms ?? 0} ms · ${formatBytes(stats.bytes ?? 0)} · ${(stats.nodes ?? 0).toLocaleString()} 节点`;
}

function statusLabel(status, stats) {
  return [status, statsLabel(stats)].filter(Boolean).join(' · ');
}

export function createJsonTools({ getText, replaceText, getDocArg }) {
  const panel = $('#jsonPanel');
  const titleEl = $('#panelTitle');
  const body = $('#panelBody');
  let current = '';
  let tableSeq = 0;
  let tableState = { offset: 0, limit: 100, sort: '', desc: false, filter: '', matched: 0 };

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

  async function docArg() {
    if (getDocArg) return getDocArg();
    return getText();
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
      <div class="panel-meta" id="qMeta">输入表达式后运行，例如 $.store.book[*].title</div>
      <pre class="panel-result" id="qOut"></pre>`;
    const run = async () => {
      if (!requireText()) return;
      const expression = $('#qExpr').value.trim();
      if (!expression) return toast('请输入查询表达式', 'error');
      try {
        const result = await api.invoke(
          'json:query',
          await docArg(),
          $('#qLang').value,
          expression
        );
        if (!result?.ok) {
          $('#qMeta').textContent = statusLabel('失败', result?.stats);
          return toast(result?.error?.message || '查询失败', 'error');
        }
        const pretty = JSON.stringify(result.value, null, 2);
        $('#qOut').textContent = pretty;
        $('#qMeta').textContent = statusLabel(`命中 ${result.count} 项`, result.stats);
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
      return undefined;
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
        const result = await api.invoke('json:schema-validate', await docArg(), schema);
        if (!result?.ok && !Array.isArray(result?.issues)) {
          $('#sMeta').textContent = statusLabel('失败', result?.stats);
          return toast(result?.error?.message || '校验失败', 'error');
        }
        const issues = result.issues || [];
        $('#sMeta').textContent = statusLabel(
          issues.length ? `不通过 · ${issues.length} 处` : '通过校验',
          result.stats
        );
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
        const result = await api.invoke('json:schema-infer', await docArg());
        if (!result?.ok) {
          $('#sMeta').textContent = statusLabel('失败', result?.stats);
          return toast(result?.error?.message || '推断失败', 'error');
        }
        $('#sSchema').value = JSON.stringify(result.schema, null, 2);
        $('#sUse').disabled = false;
        $('#sMeta').textContent = statusLabel('已推断', result.stats);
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
        const before = await docArg();
        const after = getDocArg ? await getDocArg(other, 'aux') : other;
        const result = await api.invoke('json:diff', before, after);
        if (!result?.ok) {
          $('#dMeta').textContent = statusLabel('失败', result?.stats);
          return toast(result?.error?.message || '对比失败', 'error');
        }
        const entries = result.entries || [];
        $('#dMeta').textContent = statusLabel(
          entries.length ? `${entries.length} 处差异` : '两份文档一致',
          result.stats
        );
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
        const result = await api.invoke('json:convert', await docArg(), to, from);
        if (!result?.ok) {
          $('#cMeta').textContent = statusLabel('失败', result?.stats);
          return toast(result?.error?.message || '转换失败', 'error');
        }
        $('#cOut').textContent = result.text;
        $('#cOut').dataset.value = result.text;
        $('#cMeta').textContent = statusLabel(`${result.from} → ${result.to}`, result.stats);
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
      return undefined;
    });
  }

  /* ---------- 表格 ---------- */
  async function renderTable() {
    tableState = { offset: 0, limit: 100, sort: '', desc: false, filter: '', matched: 0 };
    body.innerHTML = `
      <div class="panel-row">
        <input class="field" id="tFilter" placeholder="筛选所有列（大小写不敏感）" />
        <select class="field compact" id="tSort" style="flex:none;width:150px"><option value="">不排序</option></select>
        <button class="btn sm" id="tDesc" title="切换升降序">升序 ↑</button>
        <span class="grow"></span>
        <span class="panel-meta" id="tMeta"></span>
      </div>
      <div class="panel-table-wrap" id="tWrap"></div>
      <div class="panel-row t-pager">
        <button class="btn sm" id="tPrev">上一页</button>
        <span class="panel-meta" id="tPage"></span>
        <button class="btn sm" id="tNext">下一页</button>
      </div>`;
    if (!text()) {
      $('#tWrap').innerHTML = '<div class="panel-empty">请先输入 JSON</div>';
      return;
    }
    $('#tFilter').addEventListener(
      'input',
      debounce((event) => {
        tableState.filter = event.target.value.trim();
        tableState.offset = 0;
        loadTable();
      }, 200)
    );
    $('#tSort').addEventListener('change', (event) => {
      tableState.sort = event.target.value;
      tableState.offset = 0;
      loadTable();
    });
    $('#tDesc').addEventListener('click', () => {
      tableState.desc = !tableState.desc;
      $('#tDesc').textContent = tableState.desc ? '降序 ↓' : '升序 ↑';
      tableState.offset = 0;
      loadTable();
    });
    $('#tPrev').addEventListener('click', () => {
      tableState.offset = Math.max(0, tableState.offset - tableState.limit);
      loadTable();
    });
    $('#tNext').addEventListener('click', () => {
      if (tableState.offset + tableState.limit >= tableState.matched) return;
      tableState.offset += tableState.limit;
      loadTable();
    });
    await loadTable();
  }

  async function loadTable() {
    const seq = ++tableSeq;
    const wrap = $('#tWrap');
    if (!wrap) return;
    try {
      const result = await api.invoke(
        'json:table',
        await docArg(),
        tableState.limit,
        tableState.offset,
        tableState.sort || null,
        tableState.desc,
        tableState.filter || null
      );
      if (seq !== tableSeq) return;
      if (!result?.ok) {
        wrap.innerHTML = `<div class="panel-empty">${esc(result?.error?.message || '无法生成表格')}</div>`;
        $('#tMeta').textContent = statusLabel('失败', result?.stats);
        return;
      }
      const table = result.table || { columns: [], rows: [], total: 0, matched: 0 };
      tableState.matched = table.matched ?? table.total ?? 0;
      const sortSelect = $('#tSort');
      const previous = tableState.sort;
      sortSelect.innerHTML =
        '<option value="">不排序</option>' +
        table.columns.map((column) => `<option value="${esc(column)}">${esc(column)}</option>`).join('');
      sortSelect.value = table.columns.includes(previous) ? previous : '';
      tableState.sort = sortSelect.value;

      const arrow = (column) =>
        tableState.sort === column ? (tableState.desc ? ' ↓' : ' ↑') : '';
      const head = table.columns
        .map(
          (column) =>
            `<th data-sort="${esc(column)}" title="点击按此列排序">${esc(column)}${arrow(column)}</th>`
        )
        .join('');
      const rows = (table.rows || [])
        .map(
          (row) =>
            `<tr>${row
              .map((cell) => {
                const cellText =
                  cell === null || cell === undefined
                    ? 'null'
                    : typeof cell === 'object'
                      ? JSON.stringify(cell)
                      : String(cell);
                const nullClass = cell === null || cell === undefined ? ' class="null"' : '';
                return `<td${nullClass} data-copy="${esc(cellText)}" title="点击复制单元格">${esc(cellText)}</td>`;
              })
              .join('')}</tr>`
        )
        .join('');
      wrap.innerHTML = `<table class="panel-table"><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table>`;
      const from = table.rows?.length ? tableState.offset + 1 : 0;
      const to = tableState.offset + (table.rows?.length || 0);
      const filterText = tableState.filter ? ` · 匹配 ${tableState.matched} 行` : '';
      $('#tMeta').textContent = `共 ${table.total ?? 0} 行${filterText} · 显示 ${from}-${to} · ${statsLabel(result.stats)}`;
      $('#tPage').textContent = `${Math.floor(tableState.offset / tableState.limit) + 1} / ${Math.max(1, Math.ceil(tableState.matched / tableState.limit))}`;
      $('#tPrev').disabled = tableState.offset <= 0;
      $('#tNext').disabled = tableState.offset + tableState.limit >= tableState.matched;
      wrap.querySelectorAll('th[data-sort]').forEach((th) => {
        th.addEventListener('click', () => {
          const column = th.dataset.sort;
          if (tableState.sort === column) tableState.desc = !tableState.desc;
          else {
            tableState.sort = column;
            tableState.desc = false;
          }
          tableState.offset = 0;
          $('#tDesc').textContent = tableState.desc ? '降序 ↓' : '升序 ↑';
          loadTable();
        });
      });
    } catch (error) {
      if (seq !== tableSeq) return;
      wrap.innerHTML = `<div class="panel-empty">${esc(String(error.message || error))}</div>`;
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
    const cell = event.target.closest('td[data-copy]');
    if (cell) {
      copyText(cell.dataset.copy, '单元格已复制');
      return;
    }
    const path = event.target.closest('.p[data-path]');
    if (path) copyText(path.dataset.path, '路径已复制');
  });

  return { open, close, isOpen: () => Boolean(current) };
}
