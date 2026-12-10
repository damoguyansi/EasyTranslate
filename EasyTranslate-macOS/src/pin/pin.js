// 钉图窗口：显示截图、拖动移动、滚轮缩放、右键菜单、双击/Esc 关闭。
import { api } from '../ui/api.js';
import { showMenu, toast } from '../ui/dom.js';

const img = document.getElementById('img');
const zoomLabel = document.getElementById('zoom');
if (zoomLabel) zoomLabel.style.display = 'none';

api.on('pin:image', (payload = {}) => {
  if (payload.src) img.src = payload.src;
});
api.invoke('pin_ready').catch(() => {});

let drag = null;
window.addEventListener('pointerdown', (event) => {
  if (event.button !== 0) return;
  drag = { x: event.screenX, y: event.screenY };
  document.body.classList.add('moving');
});

window.addEventListener('pointermove', (event) => {
  if (!drag) return;
  const dx = event.screenX - drag.x;
  const dy = event.screenY - drag.y;
  drag.x = event.screenX;
  drag.y = event.screenY;
  if (dx || dy) api.invoke('pin_move', { dx, dy }).catch(() => {});
});

function endDrag() {
  drag = null;
  document.body.classList.remove('moving');
}
window.addEventListener('pointerup', endDrag);
window.addEventListener('pointercancel', endDrag);

/* 滚轮缩放：0.2×–4× */
let zoom = 1;
let zooming = false;
window.addEventListener(
  'wheel',
  (event) => {
    event.preventDefault();
    if (zooming) return;
    zooming = true;
    const factor = event.deltaY < 0 ? 1.1 : 1 / 1.1;
    api
      .invoke('pin_resize', { factor })
      .then((value) => {
        zoom = Number(value) || zoom * factor;
        if (zoomLabel) {
          zoomLabel.textContent = `${Math.round(zoom * 100)}%`;
          zoomLabel.style.display = zoom === 1 ? 'none' : 'block';
        }
      })
      .catch(() => {})
      .finally(() => {
        window.setTimeout(() => {
          zooming = false;
        }, 40);
      });
  },
  { passive: false }
);

async function copyPin() {
  try {
    await api.invoke('pin_copy');
    toast('钉图已复制');
  } catch (error) {
    toast(String(error.message || error), 'error');
  }
}

async function savePin() {
  try {
    const path = await api.invoke('pin_save');
    if (path) toast('已保存');
  } catch (error) {
    toast(String(error.message || error), 'error');
  }
}

async function resetSize() {
  try {
    await api.invoke('pin_reset_size');
    zoom = 1;
    if (zoomLabel) zoomLabel.style.display = 'none';
  } catch (error) {
    toast(String(error.message || error), 'error');
  }
}

window.addEventListener('dblclick', () => api.invoke('pin_close').catch(() => {}));
window.addEventListener('keydown', (event) => {
  const mod = event.metaKey || event.ctrlKey;
  if (event.key === 'Escape') api.invoke('pin_close').catch(() => {});
  else if (mod && event.key.toLowerCase() === 'c') copyPin();
  else if (mod && event.key.toLowerCase() === 's') savePin();
});
window.addEventListener('contextmenu', (event) => {
  event.preventDefault();
  showMenu(event.clientX, event.clientY, [
    { label: '复制', action: copyPin },
    { label: '保存…', action: savePin },
    { label: '原始大小', action: resetSize },
    '-',
    { label: '关闭', action: () => api.invoke('pin_close').catch(() => {}) },
    { label: '关闭全部钉图', action: () => api.invoke('capture:close-all-pins').catch(() => {}) }
  ]);
});
