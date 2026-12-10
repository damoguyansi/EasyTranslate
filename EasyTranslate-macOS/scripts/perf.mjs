// 性能测量：冷启动、弹窗显示耗时、常驻内存。
// 用法：先 `npm run build:release`，再 `node scripts/perf.mjs [二进制路径]`
import { spawn, execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const binary = process.argv[2] || join(root, 'src-tauri/target/release/easytranslate');
if (!existsSync(binary)) {
  console.error(`找不到二进制：${binary}\n请先执行：cargo build --release --manifest-path src-tauri/Cargo.toml`);
  process.exit(1);
}

const started = Date.now();
const child = spawn(binary, [], {
  env: { ...process.env, RUST_LOG: 'info', ET_SHOW_POPUP: '1' },
  stdio: ['ignore', 'pipe', 'pipe']
});

const metrics = { startupMs: null, popupShowUs: null, rssMb: null };
let buffer = '';

function handleLine(line) {
  if (line.includes('startup ready')) {
    metrics.startupMs = Date.now() - started;
  }
  const match = line.match(/show_popup_us=(\d+)/);
  if (match) metrics.popupShowUs = Number(match[1]);
}

for (const stream of [child.stdout, child.stderr]) {
  stream.setEncoding('utf8');
  stream.on('data', (chunk) => {
    buffer += chunk;
    let index;
    while ((index = buffer.indexOf('\n')) >= 0) {
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      handleLine(line);
    }
  });
}

function rssKb(pid) {
  try {
    return Number(execFileSync('ps', ['-o', 'rss=', '-p', String(pid)], { encoding: 'utf8' }).trim());
  } catch {
    return 0;
  }
}

function childPids(pid) {
  try {
    const output = execFileSync('pgrep', ['-P', String(pid)], { encoding: 'utf8' }).trim();
    return output ? output.split('\n').map(Number) : [];
  } catch {
    return [];
  }
}

setTimeout(() => {
  const pids = [child.pid, ...childPids(child.pid)];
  const totalKb = pids.reduce((sum, pid) => sum + rssKb(pid), 0);
  metrics.rssMb = Math.round((totalKb / 1024) * 10) / 10;
  metrics.processes = pids.length;

  console.log('');
  console.log('EasyTranslate 性能采样');
  console.log('─'.repeat(42));
  console.log(`冷启动到就绪（含 WebView 初始化） : ${metrics.startupMs ?? '—'} ms`);
  console.log(`弹窗显示（Rust show → 事件发出）  : ${metrics.popupShowUs ?? '—'} µs`);
  console.log(`常驻内存（主进程 + 直接子进程）    : ${metrics.rssMb} MB / ${metrics.processes} 个进程`);
  console.log(`二进制：${binary}`);
  console.log('注：WKWebView 的 WebContent/GPU 由系统托管，不计入上面的直接子进程。');

  child.kill('SIGTERM');
  setTimeout(() => process.exit(0), 500);
}, 5000);