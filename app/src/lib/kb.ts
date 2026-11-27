// The public address of a knowledge-base document: https://decuma.de/kb/<area>[/<subarea>...]/<slug>,
// lowercase, hyphens, umlauts as ae/oe/ue (the twin at the same address + .md). Only a published
// document gets a link; until the public mapping exists nothing is published and a source shows its
// readable title only.

/** Paths (relative to kb/, with .md) that are published. Filled from the public mapping once it exists. */
export const VEROEFFENTLICHT: ReadonlySet<string> = new Set<string>()

/** "Einkommensteuer/Anlage_V Übersicht.md" -> "einkommensteuer/anlage-v-uebersicht" */
export const kbPfad = (kb: string) =>
  kb
    .replace(/^kb\//, '')
    .replace(/\.md$/, '')
    .toLowerCase()
    .replace(/ä/g, 'ae')
    .replace(/ö/g, 'oe')
    .replace(/ü/g, 'ue')
    .replace(/ß/g, 'ss')
    .split('/')
    .map((s) => s.replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, ''))
    .join('/')

/** The link of a document, or null while it is not published. */
export const kbUrl = (kb: string, veroeffentlicht: ReadonlySet<string> = VEROEFFENTLICHT): string | null => {
  const k = kb.replace(/^kb\//, '')
  return veroeffentlicht.has(k) ? 'https://decuma.de/kb/' + kbPfad(k) : null
}
