/// <reference types="vitest/config" />
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { noMadeUpData } from './preview/guard';

// The gateway serves the built client from `dist/` on its own origin, so the
// login cookie and the event stream are same-origin. In development, Vite
// proxies the gateway's API to a gateway listening on loopback.
export default defineConfig({
  plugins: [react(), noMadeUpData()],
  server: {
    port: 5173,
    proxy: {
      '/api': process.env.MITZO_GATEWAY_URL ?? 'http://127.0.0.1:8443',
    },
  },
  build: {
    outDir: 'dist',
    rollupOptions: {
      output: {
        manualChunks(id) {
          const path = id.replaceAll('\\', '/');
          if (
            /\/node_modules\/(react|react-dom|react-router|react-router-dom|scheduler)\//.test(path)
          )
            return 'react';
        },
      },
    },
  },
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test-setup.ts'],
  },
});
