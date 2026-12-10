// 渲染进程 API：统一走 app/bridge.js（Tauri 命令 / 事件，浏览器预览退化为 mock）。
export { api } from '../app/bridge.js';
