// Fails when a Steuern subpage reached by a cross link loses its way back (src/lib/woher.ts): from
// Steuern > Fristen to Post vom Finanzamt, through a Bescheid below it and back, the way back still
// leads to Fristen; entered from its own parent page there is none. Run by `npm run check`.
import { merken, querweg, type Herkunft } from '../src/lib/woher.ts'

const von: Record<string, Herkunft> = {}
const gehe = (alt: string, neu: string, name = '') => merken(von, { path: alt.split('?')[0], hash: '#' + alt, name }, neu)
const post = '/steuern/verwaltung/post'
const fehler: string[] = []

gehe('/steuern/fristen?jahr=2026', post, 'Steuern › Fristen')
gehe(post, post + '/b1', 'Steuern › Verwaltung')
if (querweg(von, post + '/b1', '#/steuern/verwaltung')) fehler.push('a page entered from the page above it has no extra way back')
gehe(post + '/b1', post)
const w = querweg(von, post, '#/steuern/verwaltung')
if (w?.hash !== '#/steuern/fristen?jahr=2026' || w.name !== 'Steuern › Fristen') fehler.push(`the origin after a sheet: ${JSON.stringify(w)}`)
gehe('/steuern/verwaltung', post)
if (querweg(von, post, '#/steuern/verwaltung')) fehler.push('entered from its own parent: no way back of its own')

if (fehler.length) {
  console.error(fehler.join('\n'))
  process.exit(1)
}
console.log('router: the way back of a cross link survives a sheet')
