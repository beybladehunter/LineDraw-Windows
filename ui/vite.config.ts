import { defineConfig } from 'vite';

// Tauri 需要固定 port（tauri.conf.json 的 devUrl 是 http://localhost:1420）。
export default defineConfig({
  clearScreen: false,
  esbuild: { jsx: 'automatic', jsxImportSource: 'preact' },
  server: {
    port: 1420,
    strictPort: true,
    host: 'localhost',
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022', // WebView2 為 Chromium，夠新
    sourcemap: false,
  },
});
