// What the screens of the section Einnahmen share: the shapes of the instance and the state colours.
import type { Warnung } from './api'
import { bild } from './buch'
import type { Schemas } from './api'

export type Rechnung = Schemas['Rechnung']
export type Rechnungszeile = Schemas['Rechnungszeile']
export type Partner = Schemas['Geschaeftspartner']
export type Produkt = Schemas['Produkt']
export type Angebot = Schemas['Angebot']
export type Serie = Schemas['Serie']
export type Mahnzeile = Schemas['Mahnzeile']
export type Mahnfall = Schemas['Mahnfall']
export type Mahnung = Schemas['Mahnung']
export type Mahnwesen = Schemas['Mahnwesen']
export type Rechnungsangaben = Schemas['Rechnungsangaben']

export const ZUSTAENDE = ['entwurf', 'ausgestellt', 'gesendet', 'nicht_zugestellt', 'ueberfaellig', 'teilweise_bezahlt', 'bezahlt', 'written_off', 'storniert'] as const
export const WEGE = ['post', 'eigenes_mailprogramm', 'persoenlich'] as const

/** The dot of a state: attention for what needs a person, filled for what runs, hollow for the rest. */
export const punkt = (z: string) => (['ueberfaellig', 'nicht_zugestellt', 'zurueckgewiesen', 'abgelehnt'].includes(z) ? 'attn' : ['gesendet', 'teilweise_bezahlt', 'angenommen', 'aktiv'].includes(z) ? 'an' : '')

/** Warnings of the last Command, carried to the screen it leads to (issuing opens the Rechnung). */
export const hinweis = $state<{ warnungen: Warnung[] }>({ warnungen: [] })

/** The logo of the Rechnungsangaben as a data URL, loaded once per hash. */
const logos = new Map<string, Promise<string | null>>()
export function logo(hash: string | null | undefined): Promise<string | null> {
  if (!hash) return Promise.resolve(null)
  if (!logos.has(hash)) logos.set(hash, bild({ hash, media_type: 'image/png' }).catch(() => null))
  return logos.get(hash)!
}

/** The free text in the safe subset of Markdown: paragraphs, `#` headings, `-` lists, `**bold**`.
 *  Everything else stays as typed; nothing is rendered as HTML and nothing is fetched. */
export type Block = { art: 'h' | 'p' | 'ul'; zeilen: string[] }
export function markdown(text: string | null | undefined): Block[] {
  const out: Block[] = []
  for (const absatz of (text ?? '').replace(/\r/g, '').split(/\n\s*\n/)) {
    const zeilen = absatz.split('\n').filter((z) => z.trim())
    let p: string[] = []
    let ul: string[] = []
    const fertig = () => {
      if (p.length) out.push({ art: 'p', zeilen: p })
      if (ul.length) out.push({ art: 'ul', zeilen: ul })
      p = []
      ul = []
    }
    for (const z of zeilen) {
      if (/^#{1,6}\s/.test(z)) {
        fertig()
        out.push({ art: 'h', zeilen: [z.replace(/^#+\s*/, '')] })
      } else if (/^[-*]\s/.test(z)) {
        if (p.length) fertig()
        ul.push(z.replace(/^[-*]\s+/, ''))
      } else {
        if (ul.length) fertig()
        p.push(z)
      }
    }
    fertig()
  }
  return out
}
/** A line split into plain and bold parts. */
export const fett = (z: string) => z.split('**').map((text, i, all) => ({ text, fett: i % 2 === 1 && i < all.length - 1 }))
