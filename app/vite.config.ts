import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'

// The dev server forwards the API to a running instance (`decuma dev`), so the app talks to
// one origin as it does when the binary serves it.
const api = process.env.DECUMA_URL ?? 'http://127.0.0.1:8080'

export default defineConfig({
  plugins: [svelte()],
  build: { outDir: 'dist', emptyOutDir: true, assetsInlineLimit: 0 },
  server: {
    port: Number(process.env.APP_PORT ?? 5281),
    strictPort: true,
    proxy: { '/v1': api, '/health': api, '/dev': api },
  },
})
