// command.batch from a screen (ADR 0056): in parts of 50 with a key of its own each, so a repeat
// after a lost answer runs nothing twice; every item that did not run is listed with its reason, and
// what has no answer yet can be sent again under the same keys.
import { command, Problem, type Schemas } from './api'

export type Nicht = { name: string; href: string; grund: string }
export type Posten = { name: string; href: string; payload: unknown; seen?: string }
type Teil = { key: string; posten: Posten[] }
export type Ergebnis = { befehl: string; ok: number; von: number; fragen: number; nicht: Nicht[]; hinweise: { text: string; n: number }[]; offen: Teil[] }

const PRO_TEIL = 50

export async function sammeln(befehl: string, posten: Posten[]): Promise<Ergebnis> {
  const offen: Teil[] = []
  for (let i = 0; i < posten.length; i += PRO_TEIL) offen.push({ key: crypto.randomUUID(), posten: posten.slice(i, i + PRO_TEIL) })
  return weiter({ befehl, ok: 0, von: posten.length, fragen: 0, nicht: [], hinweise: [], offen })
}

/** Sends the parts without an answer, also again: an item that ran answers with its first result. */
export async function weiter(vorher: Ergebnis): Promise<Ergebnis> {
  const e: Ergebnis = { ...vorher, nicht: [...vorher.nicht], hinweise: vorher.hinweise.map((h) => ({ ...h })), offen: [...vorher.offen] }
  while (e.offen.length) {
    const { key, posten } = e.offen[0]
    let r: Schemas['BatchOutput']
    try {
      r = (await command('command.batch', { command: e.befehl, items: posten.map(({ payload, seen }) => ({ payload, seen })) }, { idempotencyKey: key })) as Schemas['BatchOutput']
    } catch (f) {
      // No answer, or the installation is busy: whether the part ran is not known, so it stays open.
      if (!(f instanceof Problem) || f.status === 0 || f.status === 409 || f.status === 429 || f.status >= 500) return e
      e.nicht.push(...posten.map((p) => ({ name: p.name, href: p.href, grund: [f.detail, f.next_step].filter(Boolean).join(' ') })))
      e.offen.shift()
      continue
    }
    e.offen.shift()
    const rest: Posten[] = []
    for (const x of r.results) {
      const p = posten[x.position]
      const ergebnis = x.result as { buchung_id?: string } | null | undefined
      if (x.status === 'done') {
        if (e.befehl === 'buchung.record' && !ergebnis?.buchung_id) e.fragen++
        else e.ok++
      } else if (x.status === 'not_run' || x.code === 'internal' || x.code === 'busy') rest.push(p)
      else e.nicht.push({ name: p.name, href: p.href, grund: [x.detail, x.next_step].filter(Boolean).join(' ') })
    }
    for (const w of r.shared_warnings) {
      const h = e.hinweise.find((x) => x.text === w.text)
      if (h) h.n += w.positions.length
      else e.hinweise.push({ text: w.text, n: w.positions.length })
    }
    // A fault stopped the part: the rest is sent on request, under a key of its own (positions differ).
    if (rest.length) return { ...e, offen: [{ key: crypto.randomUUID(), posten: rest }, ...e.offen] }
  }
  return e
}
