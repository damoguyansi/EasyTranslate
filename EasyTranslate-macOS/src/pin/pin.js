// 钉图窗口：显示截图、拖动移动、双击/Esc 关闭、右键菜单。
import { api } from '../ui/api.js';
import { showMenu } from '../ui/dom.js';

const img = document.getElementById('img');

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

window.addEventListener('dblclick', () => api.invoke('pin_close').catch(() => {}));
window.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') api.invoke('pin_close').catch(() => {});
});
window.addEventListener('contextmenu', (event) => {
  event.preventDefault();
  showMenu(event.clientX, event.clientY, [
    { label: '关闭', action: () => api.invoke('pin_close').catch(() => {}) },
    { label: '关闭全部钉图', action: () => api.invoke('capture:close-all-pins').catch(() => {}) }
  ]);
});