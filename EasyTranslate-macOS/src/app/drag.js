// 弹窗拖动：前端只负责采样指针位置，坐标换算、跨屏夹取与落盘都在 Rust。
// 不用 data-tauri-drag-region：非激活 NSPanel 未聚焦时首击只会聚焦（tauri#11605），
// macOS 27.2 的 performWindowDragWithEvent: 也有间歇失效（warp#16508）。

const DRAG_THRESHOLD = 3;
const INTERACTIVE = 'button, a, input, select, textarea, [contenteditable], [data-no-drag]';

export function initWindowDrag(api) {
  let drag = null;
  let pending = null;
  let frame = 0;

  function flush() {
    frame = 0;
    if (!pending) return;
    const { x, y } = pending;
    pending = null;
    api.invoke('popup_drag_move', { x, y }).catch(() => {});
  }

  document.addEventListener('pointerdown', (event) => {
    if (event.button !== 0) return;
    const surface = event.target.closest?.('[data-drag-surface]');
    if (!surface) return;
    if (event.target.closest(INTERACTIVE)) return;
    drag = { id: event.pointerId, x0: event.screenX, y0: event.screenY, started: false };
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
    }
    pending = { x: event.screenX, y: event.screenY };
    if (!frame) frame = requestAnimationFrame(flush);
  });

  async function end() {
    if (!drag) return;
    const started = drag.started;
    drag = null;
    document.documentElement.classList.remove('dragging');
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
    pending = null;
    if (!started) return;
    try {
      const result = await api.invoke('popup_drag_end');
      if (result?.pinned) document.dispatchEvent(new CustomEvent('et:pinned', { detail: true }));
    } catch {
      // 拖动落盘失败不影响交互
    }
  }

  document.addEventListener('pointerup', end);
  document.addEventListener('pointercancel', end);

  // 双击拖动区：恢复默认位置
  document.addEventListener('dblclick', (event) => {
    const surface = event.target.closest?.('[data-drag-surface]');
    if (!surface) return;
    if (event.target.closest(INTERACTIVE)) return;
    api.invoke('popup_reset_position').catch(() => {});
  });
}