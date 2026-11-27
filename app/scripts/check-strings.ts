// Fails when a string lacks a language, carries an em dash or an exclamation mark, or when a
// consequence line (folge.*) names no knowledge-base document, or when the kb address rule breaks. Run by `npm run check` (L0 and the gate).
import { S } from '../src/lib/strings.ts'
import { kbUrl } from '../src/lib/kb.ts'

const fehler: string[] = []
for (const [key, e] of Object.entries(S) as [string, { de?: string; en?: string; quelle?: string }][]) {
  for (const l of ['de', 'en'] as const) {
    const v = e[l]
    if (typeof v !== 'string' || v.trim() === '') fehler.push(`${key}: no ${l}`)
    else if (/[—!]/.test(v)) fehler.push(`${key}.${l}: em dash or exclamation mark`)
  }
  if (key.startsWith('folge.') && !e.quelle?.endsWith('.md')) fehler.push(`${key}: consequence line without its kb document (quelle)`)
}
// The public kb address (lib/kb.ts): no link while unpublished; published: area path, lowercase, ae/oe/ue, hyphens.
if (kbUrl('kb/einkommensteuer/anlage-v-vermietung.md') !== null) fehler.push('kbUrl: a link to an unpublished document')
if (kbUrl('kb/Umsatzsteuer/Prüfung_Vorsteuer.md', new Set(['Umsatzsteuer/Prüfung_Vorsteuer.md'])) !== 'https://decuma.de/kb/umsatzsteuer/pruefung-vorsteuer')
  fehler.push('kbUrl: the address of a published document')
if (fehler.length) {
  console.error(fehler.join('\n'))
  process.exit(1)
}
console.log(`strings: ${Object.keys(S).length} keys, German and English complete`)
