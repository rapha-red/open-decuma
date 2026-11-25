// SPDX-License-Identifier: Apache-2.0
// An agent loop on the command layer, against a local instance started with
// `decuma dev --seed muster-gmbh` (it prints `address` and `api-key`):
//
//   DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> node examples/agent.ts
//
// The loop lists its tools (zugang.werkzeuge), asks the instance whether a proposed Command would
// execute (befehl.pruefen), executes it with a Begründung and an idempotency key, and stops where a
// human has to decide (needs_human). Where the proposals come from (a model, a script) is not the
// point: here they are a fixed list.
import { Decuma, Problem, type CommandPayload } from '../src/index.ts'

const url = process.env.DECUMA_URL ?? 'http://127.0.0.1:8080'
if (!process.env.DECUMA_API_KEY) throw new Error('DECUMA_API_KEY: the api-key line of `decuma dev --seed muster-gmbh`')

// The Inhaber (a person, signed in) decides what the key may do alone: bookings up to 1000.00.
const inhaber = await new Decuma(url).anmelden('erika.muster@example.com', 'muster-passwort-2026') // leakguard: allow (password of the synthetic seed)
inhaber.mandant = (await inhaber.query('mandant.liste', {})).zeilen[0].mandant_id
await inhaber.command('freigaberichtlinie.zelle_setzen', {
  freigabeklasse: 'ledger_write',
  spalte: 'api_schluessel',
  entscheidung: 'darf_allein',
  bis_betrag: '1000.00',
})

type Buchen = CommandPayload<'buchung.buchen'>
const umbuchung = (betrag: string): Buchen => ({
  datum: '2026-01-20',
  text: 'Wechselgeld in die Kasse',
  zeilen: [
    { konto: '1600', seite: 'soll', betrag },
    { konto: '1800', seite: 'haben', betrag },
  ],
  eigenbeleg: { begruendung: 'Umbuchung zwischen eigenen Konten, kein fremder Beleg', empfaenger: 'Kasse', zweck: 'Wechselgeld' },
})

// What a model would propose: Command, payload, why.
const vorschlaege: [string, unknown, string][] = [
  ['buchung.buchen', { text: 'ohne Zeilen' }, 'Ein Fehler im Vorschlag'],
  ['buchung.buchen', umbuchung('200.00'), 'Wechselgeld fuer die Kasse'],
  ['buchung.buchen', umbuchung('5000.00'), 'Grosse Umbuchung'],
  ['buchung.buchen', umbuchung('50.00'), 'Wird nicht mehr erreicht'],
]

const agent = Decuma.fromEnv() // the API-Schluessel is bound to one Mandant; no Decuma-Mandant needed
const werkzeuge = new Map((await agent.query('zugang.werkzeuge')).map((w) => [w.name, w]))
const buchen = werkzeuge.get('buchung.buchen')!
console.log(`${werkzeuge.size} tools; buchung.buchen: ${buchen.freigabeklasse}, Begruendung required: ${buchen.begruendung_pflicht}`)

const ausgang: string[] = []
for (const [befehl, payload, begruendung] of vorschlaege) {
  if (!werkzeuge.has(befehl)) {
    ausgang.push('kein_werkzeug')
    continue
  }
  const pruefung = await agent.query('befehl.pruefen', { befehl, payload, begruendung })
  if (pruefung.ergebnis === 'braucht_menschen') {
    console.log(`stop: ${befehl} needs a human: ${pruefung.next_step}`)
    ausgang.push('braucht_menschen')
    break // hand over; do not retry, do not look for another way
  }
  if (pruefung.ergebnis === 'abgelehnt') {
    console.log(`refused: ${pruefung.code}: ${pruefung.detail} (${pruefung.next_step})`) // a model reads this and proposes again
    ausgang.push('abgelehnt')
    continue
  }
  try {
    // The same key repeats safely: a retry after a lost answer returns this result, books nothing twice.
    const p = payload as Buchen
    const ergebnis = await agent.command('buchung.buchen', p, { begruendung, idempotencyKey: `agent-beispiel-${p.zeilen[0].betrag}` })
    console.log(`done: ${befehl} -> Buchung ${ergebnis.nummer}`)
    ausgang.push('ausgefuehrt')
  } catch (e) {
    if (!(e instanceof Problem)) throw e // the handler's own refusals show only on execution
    ausgang.push(e.needsHuman ? 'braucht_menschen' : e.code)
    if (e.needsHuman) break
  }
}

if (ausgang.join() !== 'abgelehnt,ausgefuehrt,braucht_menschen') throw new Error(`unexpected outcome: ${ausgang}`)
// The Journal is the independent witness: exactly one such Buchung, also after a second run.
let n = 0
for await (const b of agent.zeilen('journal.liste', { text: 'Wechselgeld in die Kasse' })) if (b.datum === '2026-01-20') n++
if (n !== 1) throw new Error(`expected one Buchung, found ${n}`)
console.log('agent example: ok')
