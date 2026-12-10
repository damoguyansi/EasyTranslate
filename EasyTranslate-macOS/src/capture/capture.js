// 截图覆盖层：Rust 提供缩略预览与放大镜，前端负责选区/标注交互，完成时只回传形状。
import { api } from '../ui/api.js';
import { hydrateIcons } from '../ui/icons.js';
import { clamp, normRect, hitHandle, moveRect, resizeRect, pickWindow, HANDLES } from './geometry.js';

hydrateIcons();
const $ = (id) => document.getElementById(id);
const stage = $('stage');
const fx = $('fx');
const ctx = stage.getContext('2d');
const fxc = fx.getContext('2d');
const toolbar = $('toolbar');
const props = $('props');
const sizeEl = $('size');
const loupe = $('loupe');
const loupeCanvas = $('loupeCanvas');
const lctx = loupeCanvas.getContext('2d', { willReadFrequently: true });
const textInput = $('textInput');
const hint = $('hint');

const COLORS = ['#ff3b30', '#ff9500', '#ffcc00', '#34c759', '#0a84ff', '#af52de', '#ffffff', '#1c1c1e'];
const SIZES = [2, 4, 7];
const LOUPE_W = 22;
const LOUPE_H = 16;

let S;
let preview = null; // ImageBitmap（缩略图）
let previewCanvas = null; // 用于选区局部重绘的 1:1 预览
let raf = 0;
let loupeBusy = false;

function freshState() {
  return {
    session: 0,
    mode: 'annotate',
    W: innerWidth,
    H: innerHeight,
    k: 1,
    phase: 'idle',
    windows: [{ x: 0, y: 0, w: innerWidth, h: innerHeight }],
    hover: null,
    sel: null,
    fromWindow: false,
    drag: null,
    tool: null,
    color: COLORS[0],
    size: SIZES[1],
    shapes: [],
    cur: null,
    counter: 1,
    pointer: { x: -1, y: -1 },
    text: null,
    colorUnder: null
  };
}
S = freshState();

/* ================= 生命周期 ================= */
api.on('capture:open', (msg) => openSession(msg));
api.on('capture:windows', (msg) => {
  if (!S.session || (msg.session && msg.session !== S.session)) return;
  S.windows = [...(msg.rects || []), { x: 0, y: 0, w: S.W, h: S.H }];
  if (S.phase === 'idle' && S.pointer.x >= 0) {
    S.hover = pickWindow(S.windows, S.pointer);
    schedule();
  }
});
api.on('capture:reset', reset);

window.addEventListener('error', (event) => {
  api.invoke('capture:log', `overlay error: ${event.message} @${event.filename}:${event.lineno}`).catch(() => {});
});
window.addEventListener('unhandledrejection', (event) => {
  api.invoke('capture:log', `overlay rejection: ${event.reason?.message || event.reason}`).catch(() => {});
});

// 事件可能在页面加载前发出：主动拉取一次当前会话
api.invoke('capture:meta')
  .then((meta) => {
    if (meta?.session) openSession(meta);
  })
  .catch(() => {});

async function openSession(msg) {
  reset();
  api
    .invoke('capture:scroll-enabled')
    .then((enabled) => {
      const button = document.querySelector('[data-act="scroll"]');
      if (button) button.hidden = !enabled;
    })
    .catch(() => {});
  S.session = msg.session;
  S.mode = msg.mode || 'annotate';
  S.W = msg.width;
  S.H = msg.height;
  S.k = msg.scaleFactor || 1;
  S.windows = [{ x: 0, y: 0, w: S.W, h: S.H }];

  const dpr = Math.min(window.devicePixelRatio || S.k || 1, 2);
  stage.width = Math.round(S.W * dpr);
  stage.height = Math.round(S.H * dpr);
  stage.style.width = `${S.W}px`;
  stage.style.height = `${S.H}px`;
  fx.width = stage.width;
  fx.height = stage.height;
  fx.style.width = `${S.W}px`;
  fx.style.height = `${S.H}px`;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  fxc.setTransform(dpr, 0, 0, dpr, 0, 0);

  hint.textContent = S.mode === 'qr' ? '框选二维码区域，自动识别' : '单击选择窗口 · 拖动框选区域 · Esc 退出';
  document.body.classList.remove('hidden-ui');

  try {
    const buffer = await api.invoke('capture_preview');
    // Tauri 的原始响应在不同版本里可能是 ArrayBuffer 或普通数组
    const bytes = buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : new Uint8Array(buffer);
    if (!bytes.byteLength) throw new Error('预览为空');
    const blob = new Blob([bytes], { type: 'image/jpeg' });
    preview = await createImageBitmap(blob);
    previewCanvas = document.createElement('canvas');
    previewCanvas.width = preview.width;
    previewCanvas.height = preview.height;
    previewCanvas.getContext('2d').drawImage(preview, 0, 0);
  } catch (error) {
    preview = null;
    hint.textContent = '截图预览加载失败，请重试';
    api.invoke('capture:log', `preview failed: ${error?.message || error}`).catch(() => {});
  }

  paintStage();
  draw();
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      api.invoke('capture:ready', { session: S.session }).catch((error) => api.invoke('capture:log', `ready failed: ${error?.message || error}`).catch(() => {}));
    })
  );
}

function reset() {
  closePreview();
  S = freshState();
  stage.getContext('2d').clearRect(0, 0, stage.width, stage.height);
  fx.getContext('2d').clearRect(0, 0, fx.width, fx.height);
  toolbar.classList.remove('show');
  props.classList.remove('show');
  sizeEl.style.display = 'none';
  loupe.style.display = 'none';
  textInput.style.display = 'none';
  hint.textContent = '';
  document.querySelectorAll('#tools button').forEach((b) => b.classList.remove('on'));
  buildProps();
}

function closePreview() {
  preview?.close?.();
  preview = null;
  previewCanvas = null;
}

/* ================= 绘制 ================= */
// 静态层：预览图 + 暗色蒙层，只在会话开始/预览更新时绘制一次
function paintStage() {
  if (!preview) return;
  ctx.clearRect(0, 0, S.W, S.H);
  ctx.drawImage(preview, 0, 0, S.W, S.H);
  ctx.fillStyle = 'rgba(0,0,0,0.42)';
  ctx.fillRect(0, 0, S.W, S.H);
}

function schedule() {
  if (!raf) raf = requestAnimationFrame(() => ((raf = 0), draw()));
}

function draw() {
  const { W, H } = S;
  fxc.clearRect(0, 0, W, H);
  if (!preview) return;

  const box = S.sel || (S.phase === 'idle' ? S.hover : null);
  if (!box) {
    sizeEl.style.display = 'none';
    return;
  }
  // 用预览的原始像素重绘选区，保持清晰
  if (previewCanvas) {
    const sx = (box.x / W) * previewCanvas.width;
    const sy = (box.y / H) * previewCanvas.height;
    const sw = (box.w / W) * previewCanvas.width;
    const sh = (box.h / H) * previewCanvas.height;
    fxc.drawImage(previewCanvas, sx, sy, sw, sh, box.x, box.y, box.w, box.h);
  }
  if (S.sel) {
    fxc.save();
    fxc.beginPath();
    fxc.rect(box.x, box.y, box.w, box.h);
    fxc.clip();
    for (const shape of S.shapes) drawShape(ctx, shape, 1, 0, 0);
    if (S.cur) drawShape(ctx, S.cur, 1, 0, 0);
    fxc.restore();
  }
  fxc.lineWidth = S.sel ? 1 : 2.5;
  fxc.strokeStyle = '#0a84ff';
  fxc.strokeRect(box.x + 0.5, box.y + 0.5, box.w - 1, box.h - 1);
  if (S.sel && S.phase === 'ready' && !S.tool) {
    for (const handle of HANDLES(S.sel)) {
      fxc.beginPath();
      fxc.arc(handle.x, handle.y, 3.5, 0, Math.PI * 2);
      fxc.fillStyle = '#fff';
      fxc.fill();
      fxc.lineWidth = 1.5;
      fxc.strokeStyle = '#0a84ff';
      fxc.stroke();
    }
  }
  sizeEl.style.display = 'block';
  sizeEl.textContent = `${Math.round(box.w * S.k)} × ${Math.round(box.h * S.k)}`;
  sizeEl.style.left = `${clamp(box.x, 4, W - 90)}px`;
  sizeEl.style.top = `${box.y > 26 ? box.y - 24 : box.y + 6}px`;
}

function drawShape(c, shape, scale, ox, oy) {
  const X = (x) => (x - ox) * scale;
  const Y = (y) => (y - oy) * scale;
  c.save();
  c.lineJoin = 'round';
  c.lineCap = 'round';
  c.strokeStyle = c.fillStyle = shape.color;
  c.lineWidth = shape.size * scale;
  switch (shape.type) {
    case 'rect':
      c.strokeRect(X(shape.x), Y(shape.y), shape.w * scale, shape.h * scale);
      break;
    case 'ellipse':
      c.beginPath();
      c.ellipse(X(shape.x + shape.w / 2), Y(shape.y + shape.h / 2), (shape.w / 2) * scale, (shape.h / 2) * scale, 0, 0, Math.PI * 2);
      c.stroke();
      break;
    case 'arrow': {
      const x1 = X(shape.x1);
      const y1 = Y(shape.y1);
      const x2 = X(shape.x2);
      const y2 = Y(shape.y2);
      const angle = Math.atan2(y2 - y1, x2 - x1);
      const length = Math.hypot(x2 - x1, y2 - y1);
      const head = Math.min(length * 0.6, Math.max(12, shape.size * 3.6) * scale);
      c.beginPath();
      c.moveTo(x1, y1);
      c.lineTo(x2 - head * 0.8 * Math.cos(angle), y2 - head * 0.8 * Math.sin(angle));
      c.stroke();
      c.beginPath();
      c.moveTo(x2, y2);
      c.lineTo(x2 - head * Math.cos(angle - 0.45), y2 - head * Math.sin(angle - 0.45));
      c.lineTo(x2 - head * Math.cos(angle + 0.45), y2 - head * Math.sin(angle + 0.45));
      c.closePath();
      c.fill();
      break;
    }
    case 'pen':
      c.beginPath();
      shape.pts.forEach((point, index) => {
        if (index) c.lineTo(X(point.x), Y(point.y));
        else c.moveTo(X(point.x), Y(point.y));
      });
      c.stroke();
      break;
    case 'mosaic': {
      const block = Math.max(8, Math.round(10 * S.k));
      const radius = (shape.size / 2) * scale;
      const path = new Path2D();
      const dot = (x, y) => {
        path.moveTo(x + radius, y);
        path.arc(x, y, radius, 0, Math.PI * 2);
      };
      let prev = null;
      for (const point of shape.pts) {
        const x = X(point.x);
        const y = Y(point.y);
        if (prev) {
          const steps = Math.max(1, Math.ceil(Math.hypot(x - prev.x, y - prev.y) / Math.max(1, radius / 2)));
          for (let i = 1; i <= steps; i += 1) dot(prev.x + ((x - prev.x) * i) / steps, prev.y + ((y - prev.y) * i) / steps);
        } else dot(x, y);
        prev = { x, y };
      }
      c.save();
      c.clip(path);
      c.fillStyle = 'rgba(120,120,120,0.55)';
      c.fillRect(X(shape.pts[0]?.x ?? 0) - 400, Y(shape.pts[0]?.y ?? 0) - 400, S.W + 800, S.H + 800);
      c.restore();
      void block;
      break;
    }
    case 'text': {
      c.font = `600 ${shape.size * scale}px -apple-system, 'PingFang SC', sans-serif`;
      c.textBaseline = 'top';
      c.lineWidth = Math.max(2, shape.size * 0.12) * scale;
      c.strokeStyle = shape.color === '#ffffff' ? 'rgba(0,0,0,.45)' : 'rgba(255,255,255,.6)';
      shape.text.split('\n').forEach((line, index) => {
        const ty = Y(shape.y) + index * shape.size * 1.25 * scale;
        c.strokeText(line, X(shape.x), ty);
        c.fillText(line, X(shape.x), ty);
      });
      break;
    }
    case 'number': {
      const radius = (10 + shape.size * 1.6) * scale;
      c.beginPath();
      c.arc(X(shape.x), Y(shape.y), radius, 0, Math.PI * 2);
      c.fill();
      c.fillStyle = shape.color === '#ffffff' || shape.color === '#ffcc00' ? '#1c1c1e' : '#fff';
      c.font = `700 ${radius * 1.1}px -apple-system, sans-serif`;
      c.textAlign = 'center';
      c.textBaseline = 'middle';
      c.fillText(String(shape.n), X(shape.x), Y(shape.y) + radius * 0.05);
      break;
    }
    default:
      break;
  }
  c.restore();
}

/* ================= 放大镜（Rust 取块） ================= */
function updateLoupe(point) {
  if (!preview || S.phase === 'ready') {
    loupe.style.display = 'none';
    return;
  }
  let lx = point.x + 18;
  let ly = point.y + 22;
  if (lx + 140 > S.W) lx = point.x - 154;
  if (ly + 126 > S.H) ly = point.y - 140;
  loupe.style.left = `${lx}px`;
  loupe.style.top = `${ly}px`;
  loupe.style.display = 'block';

  if (loupeBusy) return;
  loupeBusy = true;
  const pointX = point.x;
  const pointY = point.y;
  api
    .invoke('capture_loupe', { x: pointX, y: pointY })
    .then(async (buffer) => {
      const data = buffer instanceof ArrayBuffer ? new Uint8ClampedArray(buffer) : new Uint8ClampedArray(buffer);
      if (data.length < LOUPE_W * LOUPE_H * 4) return;
      const bitmap = await createImageBitmap(new ImageData(data, LOUPE_W, LOUPE_H));
      lctx.imageSmoothingEnabled = false;
      lctx.fillStyle = '#000';
      lctx.fillRect(0, 0, 132, 96);
      lctx.drawImage(bitmap, 0, 0, LOUPE_W, LOUPE_H, 0, 0, 132, 96);
      bitmap.close?.();
      lctx.strokeStyle = 'rgba(10,132,255,.9)';
      lctx.lineWidth = 1;
      lctx.strokeRect(60.5, 42.5, 6, 6);
      const center = data.slice((Math.floor(LOUPE_H / 2) * LOUPE_W + Math.floor(LOUPE_W / 2)) * 4, (Math.floor(LOUPE_H / 2) * LOUPE_W + Math.floor(LOUPE_W / 2)) * 4 + 3);
      const hex = `#${[center[0], center[1], center[2]].map((v) => v.toString(16).padStart(2, '0')).join('').toUpperCase()}`;
      S.colorUnder = hex;
      $('loupePos').textContent = `${Math.round(pointX)}, ${Math.round(pointY)}`;
      $('loupeColor').innerHTML = `<i style="background:${hex}"></i>${hex}`;
    })
    .catch(() => {})
    .finally(() => {
      loupeBusy = false;
    });
}

/* ================= 工具栏 ================= */
function buildProps() {
  $('sizes').innerHTML = SIZES.map(
    (size, index) =>
      `<span class="size-dot ${size === S.size ? 'on' : ''}" data-size="${size}"><i style="width:${4 + index * 3}px;height:${4 + index * 3}px"></i></span>`
  ).join('');
  $('colors').innerHTML = COLORS.map(
    (color) => `<span class="swatch ${color === S.color ? 'on' : ''}" data-color="${color}" style="background:${color}"></span>`
  ).join('');
}
buildProps();

props.addEventListener('mousedown', (event) => {
  event.stopPropagation();
  const size = event.target.closest('[data-size]');
  const color = event.target.closest('[data-color]');
  if (size) S.size = Number(size.dataset.size);
  if (color) S.color = color.dataset.color;
  if (S.text) {
    S.text.color = S.color;
    S.text.size = textSize();
    styleTextInput();
  }
  buildProps();
});

toolbar.addEventListener('mousedown', (event) => {
  event.stopPropagation();
  event.preventDefault();
  const button = event.target.closest('button');
  if (!button) return;
  if (button.dataset.tool) setTool(S.tool === button.dataset.tool ? null : button.dataset.tool);
  else if (button.dataset.act) act(button.dataset.act);
});

function setTool(tool) {
  commitText();
  S.tool = tool;
  document.querySelectorAll('#tools button').forEach((b) => b.classList.toggle('on', b.dataset.tool === tool));
  props.classList.toggle('show', Boolean(tool));
  placeToolbar();
  document.body.style.cursor = tool === 'text' ? 'text' : 'crosshair';
  schedule();
}

function placeToolbar() {
  if (!S.sel) return;
  toolbar.classList.add('show');
  const tw = toolbar.offsetWidth;
  const th = toolbar.offsetHeight;
  const { x, y, w, h } = S.sel;
  const tx = clamp(x + w - tw, 6, S.W - tw - 6);
  let ty = y + h + 8;
  const room = props.classList.contains('show') ? th * 2 + 14 : th + 8;
  if (ty + room > S.H) ty = y - room;
  if (ty < 6) ty = clamp(y + h - room - 6, 6, S.H - room);
  toolbar.style.left = `${tx}px`;
  toolbar.style.top = `${ty}px`;
  if (props.classList.contains('show')) {
    props.style.left = `${tx}px`;
    props.style.top = `${ty + th + 6}px`;
  }
}

/* ================= 文字 ================= */
function textSize() {
  return { 2: 16, 4: 22, 7: 32 }[S.size] || 22;
}
function styleTextInput() {
  const text = S.text;
  textInput.style.left = `${text.x - 3}px`;
  textInput.style.top = `${text.y - 1}px`;
  textInput.style.color = text.color;
  textInput.style.fontSize = `${text.size}px`;
  textInput.style.fontWeight = '600';
  autoSizeText();
}
function autoSizeText() {
  textInput.style.width = '0px';
  textInput.style.height = '0px';
  textInput.style.width = `${Math.min(S.W - S.text.x, textInput.scrollWidth + 12)}px`;
  textInput.style.height = `${textInput.scrollHeight}px`;
}
function startText(point) {
  commitText();
  S.text = { x: point.x, y: point.y, color: S.color, size: textSize() };
  textInput.value = '';
  textInput.style.display = 'block';
  styleTextInput();
  setTimeout(() => textInput.focus(), 0);
}
function commitText() {
  if (!S.text) return;
  const value = textInput.value.replace(/\s+$/, '');
  if (value) S.shapes.push({ type: 'text', x: S.text.x, y: S.text.y, text: value, color: S.text.color, size: S.text.size });
  S.text = null;
  textInput.style.display = 'none';
  textInput.value = '';
  schedule();
}
textInput.addEventListener('input', autoSizeText);
textInput.addEventListener('mousedown', (event) => event.stopPropagation());
textInput.addEventListener('keydown', (event) => {
  event.stopPropagation();
  if (event.key === 'Escape' || (event.key === 'Enter' && (event.metaKey || event.ctrlKey))) {
    event.preventDefault();
    commitText();
  }
});

/* ================= 鼠标 ================= */
const pointOf = (event) => ({ x: clamp(event.clientX, 0, S.W), y: clamp(event.clientY, 0, S.H) });
const inside = (point, rect) => rect && point.x >= rect.x && point.x <= rect.x + rect.w && point.y >= rect.y && point.y <= rect.y + rect.h;

window.addEventListener('mousedown', (event) => {
  if (!preview) return;
  if (event.button === 2) {
    if (S.sel) return reselect();
    return api.invoke('capture:cancel').catch(() => {});
  }
  if (event.button !== 0) return;
  const point = pointOf(event);
  if (S.phase === 'idle') {
    S.phase = 'dragging';
    S.drag = { kind: 'new', start: point, moved: false };
    S.fromWindow = false;
    hint.textContent = '';
    return;
  }
  if (S.phase !== 'ready') return;
  if (S.tool) {
    if (!inside(point, S.sel)) return;
    if (S.tool === 'text') return startText(point);
    commitText();
    const base = { color: S.color, size: S.size };
    if (S.tool === 'rect' || S.tool === 'ellipse') S.cur = { type: S.tool, ...base, x: point.x, y: point.y, w: 0, h: 0, ox: point.x, oy: point.y };
    else if (S.tool === 'arrow') S.cur = { type: 'arrow', ...base, x1: point.x, y1: point.y, x2: point.x, y2: point.y };
    else if (S.tool === 'pen') S.cur = { type: 'pen', ...base, pts: [point] };
    else if (S.tool === 'mosaic') S.cur = { type: 'mosaic', color: '#000000', size: S.size * 5 + 6, pts: [point] };
    else if (S.tool === 'number') {
      S.shapes.push({ type: 'number', ...base, x: point.x, y: point.y, n: S.counter++ });
      schedule();
    }
    return;
  }
  const handle = hitHandle(S.sel, point);
  if (handle) S.drag = { kind: 'resize', handle, start: point, orig: { ...S.sel } };
  else if (inside(point, S.sel)) S.drag = { kind: 'move', start: point, orig: { ...S.sel } };
  else reselect(point);
});

function reselect(point) {
  commitText();
  S.shapes = [];
  S.fromWindow = false;
  S.counter = 1;
  S.sel = null;
  S.tool = null;
  setTool(null);
  toolbar.classList.remove('show');
  props.classList.remove('show');
  if (point) {
    S.phase = 'dragging';
    S.drag = { kind: 'new', start: point, moved: false };
  } else {
    S.phase = 'idle';
    S.drag = null;
    S.hover = pickWindow(S.windows, S.pointer);
  }
  schedule();
}

window.addEventListener('mousemove', (event) => {
  if (!preview) return;
  const point = pointOf(event);
  S.pointer = point;
  if (S.phase === 'idle') {
    const hover = pickWindow(S.windows, point);
    if (hover !== S.hover) {
      S.hover = hover;
      schedule();
    }
    updateLoupe(point);
    return;
  }
  if (S.phase === 'dragging' && S.drag) {
    if (!S.drag.moved && Math.hypot(point.x - S.drag.start.x, point.y - S.drag.start.y) > 3) S.drag.moved = true;
    if (S.drag.moved) S.sel = normRect(S.drag.start.x, S.drag.start.y, point.x, point.y);
    updateLoupe(point);
    schedule();
    return;
  }
  if (S.phase === 'ready') {
    if (S.cur) {
      const current = S.cur;
      if (current.type === 'rect' || current.type === 'ellipse') {
        let x2 = point.x;
        let y2 = point.y;
        if (event.shiftKey) {
          const distance = Math.max(Math.abs(x2 - current.ox), Math.abs(y2 - current.oy));
          x2 = current.ox + Math.sign(x2 - current.ox || 1) * distance;
          y2 = current.oy + Math.sign(y2 - current.oy || 1) * distance;
        }
        Object.assign(current, normRect(current.ox, current.oy, x2, y2));
      } else if (current.type === 'arrow') {
        current.x2 = point.x;
        current.y2 = point.y;
      } else current.pts.push(point);
      schedule();
      return;
    }
    if (S.drag?.kind === 'move') {
      S.sel = moveRect(S.drag.orig, point.x - S.drag.start.x, point.y - S.drag.start.y, S.W, S.H);
      placeToolbar();
      schedule();
    } else if (S.drag?.kind === 'resize') {
      S.sel = resizeRect(S.drag.orig, S.drag.handle, point, S.W, S.H);
      placeToolbar();
      schedule();
    } else if (!S.tool) {
      const handle = hitHandle(S.sel, point);
      document.body.style.cursor = handle ? handle.cursor : inside(point, S.sel) ? 'move' : 'crosshair';
    }
  }
});

window.addEventListener('mouseup', () => {
  if (!preview) return;
  if (S.phase === 'dragging') {
    const drag = S.drag;
    S.drag = null;
    if (drag.moved && S.sel && S.sel.w >= 3 && S.sel.h >= 3) {
      // 手动框选完成
      S.fromWindow = false;
    } else if (S.hover) {
      S.sel = { ...S.hover };
      S.fromWindow = true;
    } else {
      S.sel = null;
      S.phase = 'idle';
      schedule();
      return;
    }
    S.phase = 'ready';
    loupe.style.display = 'none';
    if (S.mode === 'qr') return act('qr');
    placeToolbar();
    schedule();
    return;
  }
  if (S.phase === 'ready') {
    if (S.cur) {
      const current = S.cur;
      const empty =
        ((current.type === 'rect' || current.type === 'ellipse') && (current.w < 3 || current.h < 3)) ||
        (current.type === 'arrow' && Math.hypot(current.x2 - current.x1, current.y2 - current.y1) < 5);
      if (!empty) S.shapes.push(current);
      S.cur = null;
      schedule();
    }
    S.drag = null;
  }
});

window.addEventListener('dblclick', (event) => {
  if (S.phase === 'ready' && !S.tool && inside(pointOf(event), S.sel)) act('copy');
});
window.addEventListener('contextmenu', (event) => event.preventDefault());

/* ================= 键盘 ================= */
window.addEventListener('keydown', (event) => {
  if (!preview || S.text) return;
  const mod = event.metaKey || event.ctrlKey;
  const key = event.key.toLowerCase();
  if (event.key === 'Escape') {
    event.preventDefault();
    if (S.tool) return setTool(null);
    return api.invoke('capture:cancel').catch(() => {});
  }
  if (event.key === 'Enter' && S.sel) return act('copy');
  if (mod && key === 'z') return act('undo');
  if (mod && key === 's' && S.sel) return event.preventDefault(), act('save');
  if (mod && key === 'c') {
    if (S.sel) return act('copy');
    if (S.colorUnder) {
      api.invoke('clipboard:write', S.colorUnder).catch(() => {});
      flash(`已复制颜色 ${S.colorUnder}`);
    }
    return;
  }
  if (S.phase === 'ready' && /^[1-7]$/.test(event.key)) {
    const tools = ['rect', 'ellipse', 'arrow', 'pen', 'mosaic', 'text', 'number'];
    const tool = tools[Number(event.key) - 1];
    return setTool(S.tool === tool ? null : tool);
  }
  if (S.phase === 'ready' && !S.tool && event.key.startsWith('Arrow')) {
    event.preventDefault();
    const delta = event.shiftKey ? 10 : 1;
    const dx = event.key === 'ArrowLeft' ? -delta : event.key === 'ArrowRight' ? delta : 0;
    const dy = event.key === 'ArrowUp' ? -delta : event.key === 'ArrowDown' ? delta : 0;
    S.sel = mod
      ? { ...S.sel, w: clamp(S.sel.w + dx, 4, S.W - S.sel.x), h: clamp(S.sel.h + dy, 4, S.H - S.sel.y) }
      : moveRect(S.sel, dx, dy, S.W, S.H);
    placeToolbar();
    schedule();
  }
});

let flashTimer;
function flash(message) {
  const element = $('flash');
  element.textContent = message;
  element.classList.add('show');
  clearTimeout(flashTimer);
  flashTimer = setTimeout(() => element.classList.remove('show'), 1300);
}

/* ================= 动作 ================= */
function serializeShapes() {
  return S.shapes.map((shape) => {
    switch (shape.type) {
      case 'rect':
      case 'ellipse':
        return { type: shape.type, x: shape.x, y: shape.y, w: shape.w, h: shape.h, color: shape.color, size: shape.size };
      case 'arrow':
        return { type: 'arrow', x1: shape.x1, y1: shape.y1, x2: shape.x2, y2: shape.y2, color: shape.color, size: shape.size };
      case 'pen':
        return { type: 'pen', pts: shape.pts, color: shape.color, size: shape.size };
      case 'mosaic':
        return { type: 'mosaic', pts: shape.pts, size: shape.size };
      case 'text':
        return { type: 'text', x: shape.x, y: shape.y, text: shape.text, color: shape.color, size: shape.size };
      case 'number':
        return { type: 'number', x: shape.x, y: shape.y, n: shape.n, color: shape.color, size: shape.size };
      default:
        return null;
    }
  }).filter(Boolean);
}

async function act(name) {
  if (name === 'undo') {
    if (S.text) return commitText();
    const last = S.shapes.pop();
    if (last?.type === 'number') S.counter = Math.max(1, S.counter - 1);
    schedule();
    return;
  }
  if (name === 'cancel') return api.invoke('capture:cancel').catch(() => {});
  if (!S.sel) return;
  commitText();
  if (name === 'qr' || name === 'text') {
    document.body.classList.add('hidden-ui');
    ctx.clearRect(0, 0, S.W, S.H);
    try {
      const result = await api.invoke('capture:finish', {
        action: name,
        rect: { ...S.sel },
        shapes: [],
        scaleFactor: S.k
      });
      if (result && result.ok === false) {
        document.body.classList.remove('hidden-ui');
        flash(result.message || (name === 'qr' ? '未识别到二维码' : '没有识别到文字'));
        if (S.mode === 'qr') reselect();
      }
    } catch {
      document.body.classList.remove('hidden-ui');
    }
    return;
  }
  if (name === 'scroll') {
    document.body.classList.add('hidden-ui');
    ctx.clearRect(0, 0, S.W, S.H);
    fxc.clearRect(0, 0, S.W, S.H);
    try {
      const result = await api.invoke('capture:scroll', {
        rect: { ...S.sel },
        scaleFactor: S.k
      });
      if (!result || result.ok === false) {
        throw new Error(result?.message || '滚动截图失败');
      }
      await api.invoke('capture:cancel');
    } catch (error) {
      document.body.classList.remove('hidden-ui');
      paintStage();
      schedule();
      flash(String(error.message || error));
    }
    return;
  }
  const payload = {
    action: name,
    rect: { ...S.sel },
    shapes: serializeShapes(),
    scaleFactor: S.k,
    shadow: S.fromWindow && (name === 'copy' || name === 'save' || name === 'pin')
  };
  document.body.classList.add('hidden-ui');
  ctx.clearRect(0, 0, S.W, S.H); // 立即让覆盖层消失，导出在 Rust 后台完成
  try {
    await api.invoke('capture:finish', payload);
  } catch (error) {
    flash(String(error.message || error));
  }
}