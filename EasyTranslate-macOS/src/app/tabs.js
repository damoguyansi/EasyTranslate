// 顶部标签块：滑块指示器、键盘导航、尺寸缓存（只读一次布局，切换只写 transform）。
// 设计依据：HIG 的 tab view / segmented control 指引 + Raycast/Stats 等菜单栏面板的 pill tab 尺寸。

const KEY_STEP = { ArrowLeft: -1, ArrowRight: 1 };

export function createTabs({ container, indicator, buttons, initial, onChange }) {
  if (!container || !buttons?.length) throw new Error('tabs: 缺少容器或按钮');

  const items = Array.from(buttons);
  let current = '';
  let geometry = [];

  function measure() {
    const base = container.getBoundingClientRect();
    geometry = items.map((button) => {
      const rect = button.getBoundingClientRect();
      return { left: rect.left - base.left, width: rect.width };
    });
  }

  function moveTo(index, animate = true) {
    const spot = geometry[index];
    if (!spot || !indicator) return;
    // 只在指标层写 transform / width，避免触发 flex 重排
    indicator.style.width = `${spot.width}px`;
    indicator.style.transform = `translate3d(${spot.left}px, 0, 0)`;
    if (!animate) {
      indicator.classList.add('instant');
      requestAnimationFrame(() => indicator.classList.remove('instant'));
    }
  }

  function select(tab, { animate = true, focus = false } = {}) {
    const index = items.findIndex((button) => button.dataset.tab === tab);
    if (index < 0) return;
    const previous = current;
    current = tab;
    items.forEach((button, i) => {
      const on = i === index;
      button.classList.toggle('on', on);
      button.setAttribute('aria-selected', on ? 'true' : 'false');
      button.tabIndex = on ? 0 : -1;
    });
    if (animate) moveTo(index);
    else {
      measure();
      moveTo(index, false);
    }
    if (focus) items[index].focus();
    if (previous !== tab) onChange?.(tab, previous);
  }

  function step(delta) {
    const index = items.findIndex((button) => button.dataset.tab === current);
    const next = (index + delta + items.length) % items.length;
    select(items[next].dataset.tab, { focus: true });
  }

  container.addEventListener('keydown', (event) => {
    const delta = KEY_STEP[event.key];
    if (delta) {
      event.preventDefault();
      step(delta);
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      select(items[0].dataset.tab, { focus: true });
    } else if (event.key === 'End') {
      event.preventDefault();
      select(items[items.length - 1].dataset.tab, { focus: true });
    }
  });

  const observer = new ResizeObserver(() => {
    measure();
    const index = items.findIndex((button) => button.dataset.tab === current);
    if (index >= 0) moveTo(index, false);
  });
  observer.observe(container);

  measure();
  if (initial) select(initial, { animate: false });
  else {
    const first = items.find((button) => button.classList.contains('on')) || items[0];
    select(first.dataset.tab, { animate: false });
  }

  return {
    select,
    setIndicatorVisible(visible) {
      container.classList.toggle('none', !visible);
    },
    current: () => current,
    refresh() {
      measure();
      const index = items.findIndex((button) => button.dataset.tab === current);
      if (index >= 0) moveTo(index, false);
    },
    destroy() {
      observer.disconnect();
    }
  };
}