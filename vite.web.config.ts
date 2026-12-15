import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// The phone web app (issue #6): a separate entry in web/, built to dist-web/ for Vercel.
export default defineConfig({
  root: 'web',
  plugins: [svelte()],
  server: { port: 1421, strictPort: true },
  build: { outDir: '../dist-web', emptyOutDir: true, target: 'safari15', sourcemap: false },
});
