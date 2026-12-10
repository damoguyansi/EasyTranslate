// 性能测量：冷启动、弹窗显示耗时、常驻内存（支持多次运行取 p50/p95）。
// 用法：
//   node scripts/perf.mjs                      # 默认 10 次（含 1 次预热）
//   node scripts/perf.mjs --runs 20
//   node scripts/perf.mjs --binary <path> --runs 5
import { spawn, execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));

function arg(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  return index >= 0 && process.argv[index + 1] ? process.argv[index + 1] : fallback;
}

const binary = arg('binary', join(root, 'src-tauri/target/release/easytranslate'));
const runs = Math.max(2, Number(arg('runs', 10)));
if (!existsSync(binary)) {
  console.error(`找不到二进制：${binary}\n请先执行：npm run build:release`);
  process.exit(1);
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

function percentile(values, ratio) {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return sorted[index];
}

function measureOnce() {
  return new Promise((resolve) => {
    const started = Date.now();
    const child = spawn(binary, [], {
      env: { ...process.env, RUST_LOG: 'info', ET_SHOW_POPUP: '1' },
      stdio: ['ignore', 'pipe', 'pipe']
    });
    const metrics = { startupMs: null, popupReadyMs: null, popupShowUs: null, rssMb: null };
    let buffer = '';
    let finished = false;

    const finish = (reason) => {
      if (finished) return;
      finished = true;
      const pids = [child.pid, ...childPids(child.pid)];
      const totalKb = pids.reduce((sum, pid) => sum + rssKb(pid), 0);
      metrics.rssMb = Math.round((totalKb / 1024) * 10) / 10;
      metrics.reason = reason;
      child.kill('SIGTERM');
      setTimeout(() => resolve(metrics), 300);
    };

    for (const stream of [child.stdout, child.stderr]) {
      stream.setEncoding('utf8');
      stream.on('data', (chunk) => {
        buffer += chunk;
        let index;
        while ((index = buffer.indexOf('\n')) >= 0) {
          const line = buffer.slice(0, index);
          buffer = buffer.slice(index + 1);
          if (line.includes('startup ready')) metrics.startupMs = Date.now() - started;
          const match = line.match(/show_popup_us=(\d+)/);
          if (match) metrics.popupShowUs = Number(match[1]);
          const ready = line.match(/popup_ready_ms=(\d+)/);
          if (ready) metrics.popupReadyMs = Number(ready[1]);
        }
      });
    }

    setTimeout(() => finish('timeout'), 5000);
    child.on('exit', () => finish('exit'));
  });
}

const samples = [];
for (let index = 0; index < runs; index += 1) {
  const result = await measureOnce();
  samples.push(result);
  console.log(
    `#${String(index + 1).padStart(2)} startup=${result.startupMs ?? '—'}ms ` +
      `popup=${result.popupShowUs ?? '—'}µs rss=${result.rssMb}MB (${result.reason})`
  );
}

// 第一轮通常包含 Gatekeeper / WebKit 首次预热，单独标注并从统计中剔除
const warm = samples[0];
const steady = samples.slice(1);
const startValues = steady.map((s) => s.startupMs).filter((v) => Number.isFinite(v));
const readyValues = steady.map((s) => s.popupReadyMs).filter((v) => Number.isFinite(v));
const popupValues = steady.map((s) => s.popupShowUs).filter((v) => Number.isFinite(v));
const rssValues = steady.map((s) => s.rssMb).filter((v) => Number.isFinite(v));

console.log('');
console.log('EasyTranslate 性能采样');
console.log('─'.repeat(52));
console.log(`样本数：${runs}（含 1 次预热，统计 ${steady.length} 次）`);
console.log(`预热首轮：startup=${warm.startupMs ?? '—'} ms / popup=${warm.popupShowUs ?? '—'} µs / rss=${warm.rssMb} MB`);
console.log(
  `冷启动 → 就绪    p50=${percentile(startValues, 0.5)} ms  p95=${percentile(startValues, 0.95)} ms  ` +
    `min=${Math.min(...startValues)} max=${Math.max(...startValues)}`
);
console.log(
  `弹窗预热完成     p50=${percentile(readyValues, 0.5)} ms  p95=${percentile(readyValues, 0.95)} ms`
);
console.log(
  `弹窗显示（Rust） p50=${percentile(popupValues, 0.5)} µs  p95=${percentile(popupValues, 0.95)} µs`
);
console.log(`常驻 RSS         p50=${percentile(rssValues, 0.5)} MB  max=${Math.max(...rssValues)} MB`);
console.log(`二进制：${binary}`);
console.log('注：WKWebView 的 WebContent/GPU 由系统托管，不计入应用直接子进程。');
