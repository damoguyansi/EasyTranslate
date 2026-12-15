// 结构一致性测试：命令/事件白名单、窗口与配置、版本号、资源与前端入口。
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, existsSync, readdirSync, statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const root = fileURLToPath(new URL('..', import.meta.url));
const read = (p) => readFileSync(join(root, p), 'utf8');
const readRepo = (p) => readFileSync(join(root, '..', p), 'utf8');

function walk(dir = 'src') {
  const out = [];
  for (const entry of readdirSync(join(root, dir), { withFileTypes: true })) {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) out.push(...walk(path));
    else if (path.endsWith('.js')) out.push(path);
  }
  return out;
}

/** Rust 侧注册的 Tauri 命令（generate_handler! 里的最后一级名字）。 */
function rustCommands() {
  const lib = read('src-tauri/src/lib.rs');
  const block = lib.slice(lib.indexOf('generate_handler!['), lib.indexOf('])', lib.indexOf('generate_handler![')));
  return new Set([...block.matchAll(/([a-z0-9_]+)::([a-z0-9_]+),/g)].map((m) => m[2]));
}

/** 前端适配层：旧通道 → 新命令。 */
function legacyMap() {
  const bridge = read('src/app/bridge.js');
  const block = bridge.slice(bridge.indexOf('const LEGACY'), bridge.indexOf('const PENDING'));
  const map = new Map();
  for (const m of block.matchAll(/'([^']+)':\s*\(?[^)]*\)?\s*=>\s*\[\s*'([a-z0-9_]+)'/g)) {
    map.set(m[1], m[2]);
  }
  return map;
}

const commands = rustCommands();
const legacy = legacyMap();
// Rust 侧主动推送给前端的事件（不属于命令）
const EVENTS = new Set([
  'popup:shown', 'popup:hidden', 'settings:changed', 'workspace:open', 'workspace:file',
  'capture:open', 'capture:windows', 'capture:reset', 'capture:done', 'pin:image', 'auth:qr', 'migration:notice', 'sync:changed', 'sync:error'
]);

test('每个 Rust 命令都可被前端调用或明确保留', () => {
  assert.ok(commands.size >= 20, `命令数量异常：${commands.size}`);
  for (const name of commands) {
    assert.match(name, /^[a-z][a-z0-9_]*$/, `命令命名不符合 snake_case：${name}`);
  }
  // 关键命令必须在注册表里
  for (const required of ['settings_get', 'settings_set', 'popup_set_pinned', 'popup_drag_start', 'popup_drag_move', 'popup_drag_end', 'workspace_open', 'draft_get', 'draft_set', 'app_quit']) {
    assert.ok(commands.has(required), `缺少命令 ${required}`);
  }
});

test('前端使用的旧通道都有适配或明确的未接入实现', () => {
  const bridge = read('src/app/bridge.js');
  const pendingBlock = bridge.slice(bridge.indexOf('const PENDING'), bridge.indexOf('const memory'));
  const pending = new Set([...pendingBlock.matchAll(/'([^']+)':/g)].map((m) => m[1]));
  for (const file of walk('src')) {
    if (file.startsWith('src/app/')) continue;
    for (const m of read(file).matchAll(/api\.(invoke|send|on)\('([^']+)'/g)) {
      const kind = m[1];
      const channel = m[2];
      if (kind === 'on' && EVENTS.has(channel)) continue;
      const ok = legacy.has(channel) || pending.has(channel) || commands.has(channel);
      assert.ok(ok, `${file} 使用了未适配的通道 ${channel}`);
    }
  }
});

test('Tauri 配置：窗口、最低系统、私有 API 与 CSP', () => {
  const conf = JSON.parse(read('src-tauri/tauri.conf.json'));
  // 窗口全部按需创建（popup 在托盘就绪后预热），静态配置里不应再有窗口
  assert.equal(conf.app.windows.length, 0);
  const windowsSource = read('src-tauri/src/windows.rs');
  assert.ok(windowsSource.includes('pub fn ensure_popup'));
  assert.ok(windowsSource.includes('fn ensure_workspace'));
  assert.ok(windowsSource.includes('.accept_first_mouse(true)'));
  assert.ok(windowsSource.includes('Effect::Popover'));
  assert.equal(conf.app.macOSPrivateApi, true);
  assert.equal(conf.app.withGlobalTauri, false);
  assert.equal(conf.bundle.macOS.minimumSystemVersion, '14.0');
  assert.equal(conf.bundle.macOS.hardenedRuntime, true);
  assert.ok(conf.app.security.csp.includes("default-src 'self'"));
  assert.ok(conf.app.security.csp.includes('ipc:'));
});

test('capabilities 只开放最小窗口权限', () => {
  const cap = JSON.parse(read('src-tauri/capabilities/default.json'));
  assert.equal(cap.identifier, 'default');
  assert.ok(cap.permissions.includes('core:default'));
  assert.ok(cap.permissions.includes('core:window:allow-start-dragging'));
  assert.ok(!cap.permissions.some((p) => p.startsWith('shell:')));
  assert.deepEqual(cap.windows.sort(), ['overlay', 'pin-*', 'popup', 'workspace']);
});

test('版本号三处一致', () => {
  const pkg = JSON.parse(read('package.json'));
  const conf = JSON.parse(read('src-tauri/tauri.conf.json'));
  const cargo = read('src-tauri/Cargo.toml');
  assert.equal(pkg.version, conf.version);
  assert.ok(
    cargo.includes(`version = "${pkg.version}"`),
    `Cargo.toml 版本号与 package.json 不一致（期望 ${pkg.version}）`,
  );
});

test('Auth 加密同步后端与设置入口', () => {
  const sync = read('src-tauri/src/sync.rs');
  assert.ok(sync.includes('Argon2id'), '缺少 Argon2id 派生');
  assert.ok(sync.includes('Aes256Gcm'), '缺少 AES-256-GCM');
  assert.ok(sync.includes('tombstones'), '缺少删除墓碑合并');
  assert.ok(read('src-tauri/src/lib.rs').includes('sync::sync_run'), '缺少同步命令注册');
  assert.ok(read('src-tauri/src/auth_commands.rs').includes('spawn_push'), 'Auth 改动未触发同步');
  assert.ok(read('src/popup/index.html').includes('数据同步'), '设置页缺少同步入口');
  assert.ok(read('src/popup/settings.js').includes('sync_enable'), '设置页缺少启用逻辑');
  assert.ok(read('src/popup/auth.js').includes('sync_unlock'), 'Auth 页缺少解锁入口');
  assert.ok(read('src/popup/auth.js').includes('autoPullSync'), '缺少自动拉取');
  assert.ok(sync.includes('sync_restore'), '缺少记住设备恢复');
  assert.ok(read('src/popup/auth.js').includes('sync_restore'), 'Auth 页未自动恢复同步密钥');
  assert.ok(read('src/popup/settings.js').includes('remember'), '设置页缺少记住此设备');
  assert.ok(sync.includes('detect_conflicts'), '缺少冲突检测');
  assert.ok(sync.includes('lastConflicts'), '缺少冲突记录');
  assert.ok(read('src/popup/settings.js').includes('lastError'), '设置页未展示同步失败');
  assert.ok(sync.includes('sync_resolve'), '缺少冲突解决命令');
  assert.ok(read('src/popup/settings.js').includes('sync_resolve'), '设置页缺少冲突处理');
  assert.ok(read('src/popup/settings.js').includes('sync_test'), '缺少连接测试');
  assert.ok(read('src/popup/settings.js').includes('data-kind'), '缺少服务选择');
  assert.ok(read('src/popup/settings.js').includes('iCloud Drive'), '缺少 iCloud 选项');
  assert.ok(read('src-tauri/src/sync.rs').includes('sync_test'), '缺少 sync_test 命令');
  assert.ok(read('src-tauri/src/sync.rs').includes('sync_preview'), '缺少合并预览命令');
  assert.ok(read('src-tauri/src/sync.rs').includes('read_all'), '缺少冲突副本读取');
  assert.ok(read('src/popup/settings.js').includes('sync_preview'), '启用前缺少合并预览');
  assert.ok(read('src-tauri/src/sync_remote.rs').includes('et-probe'), 'WebDAV 缺少写探针');
  assert.ok(read('src-tauri/src/sync_remote.rs').includes('RemoteKind::WebDav'), '缺少 WebDAV 实现');
  assert.ok(read('src-tauri/src/sync_remote.rs').includes('ICloud'), '缺少 iCloud 实现');
});

test('首页可编辑与窗口圆角', () => {
  assert.ok(existsSync(join(root, 'src/app/home.js')), '缺少首页布局模块');
  const home = read('src/app/home.js');
  assert.ok(home.includes('normalizeHomeTabs'));
  assert.ok(home.includes('tab-overflow'));
  assert.ok(home.includes('home:edit'));
  assert.ok(home.includes('visibleOrder() : null'), '保存顺序必须先于 DOM 重排读取');
  assert.ok(read('src/popup/main.js').includes('__etHomeTest'), '缺少首页编辑运行态自检');
  const main = read('src/popup/main.js');
  assert.ok(main.includes('initHome'));
  assert.ok(read('src-tauri/src/store.rs').includes('homeTabs'));
  assert.ok(read('src-tauri/src/windows.rs').includes('apply_round_corners'));
  assert.ok(read('src-tauri/crates/et-macos/src/windows.rs').includes('set_rounded_corners'));
});

test('截图覆盖层：OCR 入口与双层画布', () => {
  const html = read('src/capture/index.html');
  assert.ok(html.includes('data-act="text"'), '缺少 OCR 按钮');
  assert.ok(html.includes('id="fx"'), '缺少动态层画布');
  const capture = read('src/capture/capture.js');
  assert.ok(capture.includes('paintStage'), '缺少静态层绘制');
  const commands = read('src-tauri/src/capture.rs');
  assert.ok(commands.includes('et_macos::ocr::recognize_text'), '未接入 Vision OCR');
  assert.ok(read('src-tauri/crates/et-macos/src/ocr.rs').includes('VNRecognizeTextRequest'));
  assert.ok(commands.includes('with_window_shadow'), '未接入窗口阴影');
  assert.ok(commands.includes('et_macos::pin::show'), '未接入原生钉图');
  assert.ok(commands.includes('ET_WEBVIEW_PIN'), '缺少 WebView 钉图回退开关');
  assert.ok(read('src-tauri/crates/et-macos/src/scroll_tap.rs').includes('ScrollMonitor'), '缺少滚动事件监听');
  assert.ok(html.includes('data-act="scroll"') && html.includes('hidden'), '滚动截图按钮缺少实验门控');
  assert.ok(commands.includes('ET_SCROLL_EXPERIMENTAL'), '缺少滚动截图环境门控');
  const overlay = read('src-tauri/crates/et-macos/src/overlay.rs');
  assert.ok(overlay.includes('ETNativeOverlayView'), '缺少原生覆盖层视图');
  assert.ok(overlay.includes('NativeShape'), '缺少原生标注结构');
  assert.ok(overlay.includes('bezierPathWithOvalInRect'), '缺少椭圆标注绘制');
  assert.ok(overlay.includes('Mosaic'), '缺少马赛克标注');
  assert.ok(overlay.includes('draw_overlay_text'), '缺少选区尺寸标签绘制');
  assert.ok(overlay.includes('toolbar_layout'), '缺少原生工具条布局');
  assert.ok(overlay.includes('draw_icon'), '缺少工具条图标绘制');
  assert.ok(overlay.includes('mouseMoved') || overlay.includes('mouse_moved'), '缺少放大镜鼠标跟踪');
  assert.ok(overlay.includes('setAcceptsMouseMovedEvents'), '缺少鼠标移动事件接收');
  assert.ok(commands.includes('ET_NATIVE_CAPTURE'), '缺少原生截图开关');
  assert.ok(commands.includes('show_native_capture'), '缺少原生截图流程');
  assert.ok(overlay.includes('SAVE_HANDLER') && overlay.includes('PIN_HANDLER'), '缺少保存/钉图回调');
  assert.ok(overlay.includes('save_png'), '缺少保存面板');
  assert.ok(overlay.includes('NativeShape::Number'), '缺少序号标注');
  assert.ok(overlay.includes('NativeShape::Text'), '缺少文字标注');
  assert.ok(overlay.includes('commitText'), '缺少文字提交处理');
  assert.ok(overlay.includes('colorAtX_y'), '缺少放大镜取色');
  assert.ok(overlay.includes('sRGBColorSpace'), '缺少取色色彩空间转换');
  assert.ok(overlay.includes('OCR_HANDLER'), '缺少 OCR 动作');
  assert.ok(commands.includes('recognize_text'), '缺少 OCR 识别调用');
  assert.ok(read('src-tauri/crates/et-macos/src/pin.rs').includes('PinView'), '缺少原生钉图视图');
  assert.ok(capture.includes('fromWindow'), '未区分窗口/框选');
});

test('弹窗结构与拖动/标签改造已落地', () => {
  const html = read('src/popup/index.html');
  assert.ok(html.includes('class="titlebar" data-drag-surface'));
  assert.ok(html.includes('role="tablist"'));
  assert.equal((html.match(/role="tab"/g) || []).length, 5);
  assert.ok(html.includes('class="tab-ind" id="tabInd"'));
  assert.ok(html.includes('../ui/tabs.css'));
  for (const file of ['src/ui/tabs.css', 'src/app/tabs.js', 'src/app/drag.js', 'src/app/bridge.js']) {
    assert.ok(existsSync(join(root, file)), `缺少 ${file}`);
  }
  const drag = read('src/app/drag.js');
  assert.ok(drag.includes('popup_drag_start'));
  assert.ok(drag.includes('popup_drag_move'), '缺少弹窗拖动移动');
  assert.ok(drag.includes('requestAnimationFrame'), 'pointermove 必须 rAF 合帧，不能逐帧 IPC');
  assert.ok(drag.includes('DRAG_TIMEOUT_MS = 15000'), '缺少 15s 兜底结束');
  assert.ok(drag.includes('popup_reset_position'), '缺少双击复位命令');
  const moveBlock = drag.slice(drag.indexOf("addEventListener('pointermove'"), drag.indexOf('async function end'));
  assert.ok(!moveBlock.includes("api.invoke('popup_drag_move'"), 'pointermove 中不应直接 invoke move');
  const dragRust = read('src-tauri/src/drag.rs');
  assert.ok(dragRust.includes('pointer_point'), '跨屏夹取必须使用指针位置');
  assert.ok(dragRust.includes('normalize_position'), 'popupPosition 必须是归一化坐标');
  assert.ok(dragRust.includes('screenId'), 'popupPosition 必须保存 screenId');
  assert.ok(dragRust.includes('Duration::from_millis(8)'), 'Rust 侧需要 8ms 位移合并');
  assert.ok(read('src-tauri/src/windows.rs').includes('ScaleFactorChanged'), '分辨率变化未触发回正');
  assert.ok(read('src/workspace/main.js').includes('window_start_drag'), '工作台应使用原生拖动');
  assert.ok(!/setAttribute\(\s*'data-tauri-drag-region'/.test(drag), '不使用聚焦相关的系统拖动');
});

test('不再依赖 jsQR / Electron 页面入口', () => {
  for (const file of walk('src')) {
    const source = read(file);
    assert.ok(!source.includes("from 'jsqr'"), `${file} 仍引用 jsqr`);
  }
  assert.ok(!existsSync(join(root, 'src/ui/qr.js')));
  assert.ok(existsSync(join(root, 'src/popup/index.html')));
  assert.ok(existsSync(join(root, 'src/workspace/index.html')));
  assert.ok(existsSync(join(root, 'src/capture/index.html')));
  const vite = read('vite.config.js');
  assert.ok(vite.includes("['popup', 'workspace', 'capture', 'pin']"));
  assert.ok(existsSync(join(root, 'src/pin/index.html')));
});

test('打包资源与签名材料存在', () => {
  for (const file of [
    'src-tauri/icons/icon.icns',
    'src-tauri/icons/tray.png',
    'src-tauri/icons/tray@2x.png',
    'src-tauri/resources/entitlements.mac.plist',
    'src-tauri/resources/Info.plist'
  ]) {
    assert.ok(existsSync(join(root, file)), `缺少 ${file}`);
  }
  const plist = read('src-tauri/resources/Info.plist');
  assert.ok(plist.includes('LSUIElement'));
  assert.ok(plist.includes('NSScreenCaptureUsageDescription'));
  const entitlements = read('src-tauri/resources/entitlements.mac.plist');
  assert.ok(!entitlements.includes('apple-events'), 'Apple Events 权限应已移除');
  const info = statSync(join(root, 'src-tauri/Cargo.toml'));
  assert.ok(info.isFile());
});

test('JSON 大文档：docId 文档池 + async spawn_blocking + generation/stats', () => {
  const tools = read('src-tauri/src/tools.rs');
  for (const command of [
    'json_query',
    'json_schema_validate',
    'json_diff',
    'json_convert',
    'json_table',
    'json_repair',
    'json_format'
  ]) {
    assert.match(
      tools,
      new RegExp(`pub async fn ${command}\\(`),
      `${command} 必须是 async 命令`
    );
  }
  assert.ok(tools.includes('spawn_blocking'), '缺少 spawn_blocking');
  assert.ok(tools.includes('JSON_TIMEOUT'), '缺少超时');
  assert.ok(tools.includes('cancelled_response'), '缺少 generation 覆盖旧结果');
  assert.ok(tools.includes('"stats"') && tools.includes('"nodes"'), '缺少统一 stats');
  assert.ok(tools.includes('pub async fn json_doc_put'), '缺少文档池写入命令');
  assert.ok(tools.includes('pub fn json_path'), '缺少 json_path 命令');

  const docs = read('src-tauri/src/json_docs.rs');
  assert.ok(docs.includes('MAX_DOCS'));
  assert.ok(docs.includes('JsonRuns'));
  assert.ok(read('src-tauri/src/lib.rs').includes('tools::json_doc_put'));
  assert.ok(read('src-tauri/src/lib.rs').includes('tools::json_path'));

  const bridge = read('src/app/bridge.js');
  assert.ok(bridge.includes('const docArg'), 'bridge 缺少 docId/text 适配');
  assert.ok(bridge.includes("'json:doc-put'"));
  assert.ok(bridge.includes("'json:path'"));

  const main = read('src/workspace/main.js');
  assert.ok(main.includes("api.invoke('json:parse'"), '工作台应通过 parse 建立文档池');
  assert.ok(main.includes('docState'));
  assert.ok(main.includes("api.invoke('json:doc-put'"));
  assert.ok(main.includes("api.invoke('json:path'"));

  const panel = read('src/workspace/json-tools.js');
  assert.ok(panel.includes('getDocArg'), '工具面板必须传 docId');
  assert.ok(panel.includes('statsLabel'), '工具面板必须显示 stats');
});

test('§5.14 契约：Smart 格式、json_path、表格排序/筛选/单元格复制', () => {
  const tools = read('src-tauri/src/tools.rs');
  assert.ok(tools.includes('FormatStyle::parse'), 'json_format 缺少 style 参数');
  assert.ok(tools.includes('to_table_query'), 'json_table 未接排序/筛选');
  assert.ok(tools.includes('node_path'), 'json_path 未接路径转换');

  const format = read('src-tauri/crates/et-core/src/json/format.rs');
  assert.ok(format.includes('FormatStyle::Smart'));
  assert.ok(format.includes('pub fn format_smart'));
  const table = read('src-tauri/crates/et-core/src/json/table.rs');
  assert.ok(table.includes('sort'));
  assert.ok(table.includes('filter'));
  assert.ok(table.includes('matched'));
  assert.ok(existsSync(join(root, 'src-tauri/crates/et-core/src/json/path.rs')));

  const html = read('src/workspace/index.html');
  assert.ok(html.includes('id="smart"'), '缺少 Smart 格式按钮');
  assert.ok(html.includes('id="pathJson"') && html.includes('id="pathJq"'), '缺少 JSONPath/jq 按钮');
  const panel = read('src/workspace/json-tools.js');
  assert.ok(panel.includes('tFilter'), '表格缺少筛选');
  assert.ok(panel.includes('data-sort'), '表格缺少排序');
  assert.ok(panel.includes('data-copy'), '表格缺少单元格复制');
  assert.ok(panel.includes('requestData') || panel.includes('json:table'), '表格未走 Rust');
});

test('文档、性能口径与 CI 配置一致', () => {
  const readme = read('README.md');
  assert.ok(readme.includes('release-macos.yml'));
  assert.ok(!readme.includes('release-macos-tauri.yml'));
  assert.ok(readme.includes('110 项'), 'README 测试数量应为 110（app 28 + et-core 68 + et-macos 14）');
  assert.ok(!readme.includes('待接入'), '双击复位不应再写待接入');
  assert.ok(readme.includes('范围变更'), '缺少 Auth 同步范围变更说明');

  const perf = read('docs/performance.md');
  assert.ok(perf.includes('158'));
  assert.ok(!perf.includes('137 ms'), '性能文档仍有旧 p50=137');
  assert.ok(perf.includes('19.1'));
  assert.ok(!perf.includes('17.9'), '性能文档仍有旧 dmg 体积');
  assert.ok(perf.includes('--runs 20'), '性能文档应说明多次采样');
  assert.ok(perf.includes('WebKit'), '性能文档应标注 RSS 统计口径');
  assert.ok(perf.includes('延期'), '性能文档应标注 SCK/原生钉图延期');

  for (const file of ['docs/json-features.md', 'docs/migration.md', 'docs/release.md']) {
    assert.ok(existsSync(join(root, file)), `缺少 ${file}`);
  }
  const cutover = read('docs/cutover.md');
  assert.ok(cutover.includes('[x]'), 'cutover 前置条件应如实勾选');
  assert.ok(cutover.includes('[ ]'), 'cutover 未验证项应保留空勾选框');
  assert.ok(!cutover.includes('已完成）\n\n> 2026-12：已执行切换。'), 'cutover 标题不应笼统写已完成');

  const ci = readRepo('.github/workflows/ci.yml');
  assert.ok(!ci.includes('ci-tauri.yml'));
  assert.ok(ci.includes('cargo deny check'), 'CI 缺少 cargo deny');
  assert.ok(ci.includes('check-dmg-size.sh'), 'CI 缺少 dmg 体积检查');
  const release = readRepo('.github/workflows/release-macos.yml');
  assert.ok(release.includes('check-dmg-size.sh'), '发布流程缺少 dmg 体积检查');
  assert.ok(existsSync(join(root, 'deny.toml')), '缺少 deny.toml');
});

test('安全：签名凭据不入库，滚动提示不启动 osascript', () => {
  const ignore = read('.gitignore');
  assert.ok(ignore.includes('signing/*.p12'));
  assert.ok(ignore.includes('signing/p12-password.txt'));
  assert.ok(read('signing/README.md').includes('secrets'));

  const capture = read('src-tauri/src/capture.rs');
  assert.ok(!capture.includes('osascript'), '滚动截图不应启动 osascript');
  assert.ok(capture.includes('.notification()'), '滚动截图应使用 Rust 原生通知');
  assert.ok(read('src-tauri/Cargo.toml').includes('tauri-plugin-notification'));
});
