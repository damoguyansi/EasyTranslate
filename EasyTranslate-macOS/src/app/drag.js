// 弹窗拖动：前端只负责采样指针位置，坐标换算、跨屏夹取与落盘都在 Rust。
// 不用 data-tauri-drag-region：非激活 NSPanel 未聚焦时首击只会聚焦（tauri#11605），
// macOS 27.2 的 performWindowDragWithEvent: 也有间歇失效（warp#16508）。
//
// 性能约束（计划 §5.12）：pointermove 只更新最新坐标，requestAnimationFrame 合帧，
// 每帧最多一次 IPC；Rust 侧再用 8ms 定时器合并位移。15s 兜底结束，避免丢失 pointerup。

const DRAG_THRESHOLD = 3;
const DRAG_TIMEOUT_MS = 15000;
const INTERACTIVE = 'button, a, input, select, textarea, [contenteditable], [data-no-drag]';

export function initWindowDrag(api) {
  let drag = null;
  let frame = 0;
  let pending = null;

  function sendPending() {
    frame = 0;
    if (!pending || !drag) return;
    const point = pending;
    pending = null;
    // 每帧最多一次 IPC；Rust 侧还会按 8ms 合并。
    api.invoke('popup_drag_move', { x: point.x, y: point.y }).catch(() => {});
  }

  function queueMove(x, y) {
    pending = { x, y };
    if (!frame) frame = requestAnimationFrame(sendPending);
  }

  function flushPending() {
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
    if (!pending) return Promise.resolve();
    const point = pending;
    pending = null;
    return api.invoke('popup_drag_move', { x: point.x, y: point.y }).catch(() => {});
  }

  document.addEventListener('pointerdown', (event) => {
    if (event.button !== 0) return;
    const surface = event.target.closest?.('[data-drag-surface]');
    if (!surface) return;
    if (event.target.closest(INTERACTIVE)) return;
    if (drag) return;
    drag = {
      id: event.pointerId,
      x0: event.screenX,
      y0: event.screenY,
      started: false,
      timer: 0
    };
    try {
      surface.setPointerCapture(event.pointerId);
    } catch {
      // 个别元素不支持指针捕获，退化为普通事件流
    }
  });

  document.addEventListener('pointermove', (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const dx = event.screenX - drag.x0;
    const dy = event.screenY - drag.y0;
    if (!drag.started) {
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      drag.started = true;
      document.documentElement.classList.add('dragging');
      api.invoke('popup_drag_start', { x: drag.x0, y: drag.y0 }).catch(() => {});
      // 15s 兜底：即使 pointerup/pointercancel 丢失也能结束拖动并落盘。
      drag.timer = setTimeout(() => end('timeout'), DRAG_TIMEOUT_MS);
    }
    queueMove(event.screenX, event.screenY);
  });

  async function end(reason = 'pointer') {
    if (!drag) return;
    const current = drag;
    drag = null;
    if (current.timer) clearTimeout(current.timer);
    document.documentElement.classList.remove('dragging');
    if (!current.started) {
      pending = null;
      return;
    }
    await flushPending();
    try {
      const result = await api.invoke('popup_drag_end', { reason });
      if (result?.pinned) document.dispatchEvent(new CustomEvent('et:pinned', { detail: true }));
    } catch {
      // 拖动落盘失败不影响交互
    }
  }

  document.addEventListener('pointerup', () => end('pointerup'));
  document.addEventListener('pointercancel', () => end('pointercancel'));

  // 双击拖动区：恢复默认位置（命令见 Rust windows::reset_popup_position）
  document.addEventListener('dblclick', (event) => {
    const surface = event.target.closest?.('[data-drag-surface]');
    if (!surface) return;
    if (event.target.closest(INTERACTIVE)) return;
    api.invoke('popup_reset_position').catch(() => {});
  });
}
