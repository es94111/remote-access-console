import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  server: {
    port: 3000,
    proxy: {
      // 開發時把 /api 代理到 Rust API 伺服器
      '/api': {
        target: 'http://localhost:21114',
        changeOrigin: true,
      },
    },
  },
});
