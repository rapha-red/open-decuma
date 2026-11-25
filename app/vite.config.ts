import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'
import { readFileSync } from 'node:fs'

// The names of the Commands and queries, for the one place that keeps them out of the texts a person reads (api.ts).
const befehle = Object.keys(JSON.parse(readFileSync('../openapi/openapi.json', 'utf8')).paths)
  .filter((p) => /^\/v1\/(commands|queries)\//.test(p))
  .map((p) => p.split('/')[3])
  .filter((n) => n.includes('.'))

// The dev server forwards the API to a running instance (`decuma dev`), so the app talks to
// one origin as it does when the binary serves it.
const api = process.env.DECUMA_URL ?? 'http://127.0.0.1:8080'

export default defineConfig({
  plugins: [svelte()],
  define: { __BEFEHLE__: JSON.stringify(befehle) },
  build: { outDir: 'dist', emptyOutDir: true, assetsInlineLimit: 0 },
  server: {
    port: Number(process.env.APP_PORT ?? 5281),
    strictPort: true,
    proxy: { '/v1': api, '/health': api, '/dev': api },
  },
})
