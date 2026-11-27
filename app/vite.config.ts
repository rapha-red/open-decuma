import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'
import { readFileSync } from 'node:fs'

const openapi = JSON.parse(readFileSync('../openapi/openapi.json', 'utf8'))
// The names of the Commands and queries, for the one place that keeps them out of the texts a person reads (api.ts).
const befehle = Object.keys(openapi.paths)
  .filter((p) => /^\/v1\/(commands|queries)\//.test(p))
  .map((p) => p.split('/')[3])
  .filter((n) => n.includes('.'))
// The Commands and queries that act on a Mandant: the app never calls them before one is chosen (api.ts).
const mandantBefehle = Object.values(openapi.paths)
  .map((p: any) => p.post)
  .filter((o: any) => o?.['x-decuma']?.scope === 'mandant')
  .map((o: any) => o.operationId)

// The Commands and queries whose payload takes betrieb_id: the app names the active Betrieb (api.ts).
const schemas = openapi.components.schemas
const betriebBefehle = Object.values(openapi.paths)
  .map((p: any) => p.post)
  .filter((o: any) => {
    const pl = o?.requestBody?.content?.['application/json']?.schema?.properties?.payload
    const s = pl?.$ref ? schemas[pl.$ref.split('/').pop()] : pl
    return !!s?.properties?.betrieb_id
  })
  .map((o: any) => o.operationId)

// The dev server forwards the API to a running instance (`decuma dev`), so the app talks to
// one origin as it does when the binary serves it.
const api = process.env.DECUMA_URL ?? 'http://127.0.0.1:8080'

export default defineConfig({
  plugins: [svelte()],
  define: { __BEFEHLE__: JSON.stringify(befehle), __MANDANT_BEFEHLE__: JSON.stringify(mandantBefehle), __BETRIEB_BEFEHLE__: JSON.stringify(betriebBefehle) },
  build: { outDir: 'dist', emptyOutDir: true, assetsInlineLimit: 0 },
  server: {
    port: Number(process.env.APP_PORT ?? 5281),
    strictPort: true,
    proxy: { '/v1': api, '/health': api, '/dev': api },
  },
})
