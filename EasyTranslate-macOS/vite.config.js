// 渲染进程多页面构建（Tauri 版：pin 改为原生窗口，不再有页面入口）
import { defineConfig } from 'vite';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('./src', import.meta.url));
const pages = ['popup', 'workspace', 'capture', 'pin'];

export default defineConfig({
  root,
  base: './',
  build: {
    outDir: resolve(root, '../dist'),
    emptyOutDir: true,
    target: 'safari17',
    modulePreload: false,
    sourcemap: false,
    rollupOptions: {
      input: Object.fromEntries(pages.map((p) => [p, resolve(root, p, 'index.html')])),
      output: {
        manualChunks(id) {
          if (id.includes('@codemirror') || id.includes('@lezer')) return 'codemirror';
          return undefined;
        }
      }
    }
  },
  server: { port: 5173, strictPort: true }
});