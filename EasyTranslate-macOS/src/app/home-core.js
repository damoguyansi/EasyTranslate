// 首页标签布局的纯逻辑（无 DOM 依赖，便于单测）。

export const FEATURES = [
  { id: 'translate', label: '翻译' },
  { id: 'password', label: '密码' },
  { id: 'auth', label: 'Auth' },
  { id: 'json', label: 'JSON' },
  { id: 'codec', label: '编码' }
];

export const DEFAULT_HOME_TABS = FEATURES.map((feature) => feature.id);
export const MAX_TABS = 5;

/** 过滤未知项、去重、截断到 5 个；为空时回退默认顺序。 */
export function normalizeHomeTabs(value) {
  const list = Array.isArray(value) ? value.map(String) : [];
  const seen = new Set();
  const result = [];
  for (const id of list) {
    if (!FEATURES.some((feature) => feature.id === id) || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
    if (result.length >= MAX_TABS) break;
  }
  return result;
}
