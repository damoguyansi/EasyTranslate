import test from 'node:test';
import assert from 'node:assert/strict';
import { DEFAULT_HOME_TABS, FEATURES, MAX_TABS, normalizeHomeTabs } from '../src/app/home-core.js';

test('默认首页不超过 5 个且都是已知功能', () => {
  assert.ok(DEFAULT_HOME_TABS.length <= MAX_TABS);
  for (const id of DEFAULT_HOME_TABS) {
    assert.ok(FEATURES.some((feature) => feature.id === id));
  }
});

test('规范化会过滤未知项、去重并截断', () => {
  const result = normalizeHomeTabs([
    'json',
    'unknown',
    'json',
    'translate',
    'password',
    'auth',
    'codec'
  ]);
  assert.deepEqual(result, ['json', 'translate', 'password', 'auth', 'codec']);
  assert.equal(result.length, MAX_TABS);
});

test('空或非法输入回退默认顺序', () => {
  assert.deepEqual(normalizeHomeTabs([]), []);
  assert.deepEqual(normalizeHomeTabs(null), []);
  assert.deepEqual(normalizeHomeTabs('json'), []);
});

test('只保留用户选择顺序', () => {
  assert.deepEqual(normalizeHomeTabs(['codec', 'translate']), ['codec', 'translate']);
});
