// SPDX-License-Identifier: Apache-2.0
// Signs in to a local instance started with `decuma dev --seed muster-gmbh` and prints the Journal
// totals of each Mandant:  DECUMA_URL=http://127.0.0.1:<port> node examples/muster.ts
import { Decuma } from '../src/index.ts'

const d = new Decuma(process.env.DECUMA_URL ?? 'http://127.0.0.1:8080')
d.token = (await d.command('sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' })).token // leakguard: allow (password of the synthetic seed)
for (const m of (await d.query('mandant.liste', {})).zeilen) {
  d.mandant = m.mandant_id
  const j = await d.query('journal.liste', {})
  console.log(`${m.anzeigename}: ${j.gesamt} Buchungen, Soll ${j.soll} Haben ${j.haben}`)
}
