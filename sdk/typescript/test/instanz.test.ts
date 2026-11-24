// SPDX-License-Identifier: Apache-2.0
// Against a running instance with the Muster GmbH seed (scripts/sdk.sh test starts one): DECUMA_URL=... npm test
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { Decuma, Problem } from '../src/index.ts'

const url = process.env.DECUMA_URL
if (!url) throw new Error('DECUMA_URL of an instance started with decuma dev --seed muster-gmbh')

test('sign in, read, and a refusal as Problem', async () => {
  const d = new Decuma(url)
  await assert.rejects(d.query('mandant.liste', {}), (e: unknown) => e instanceof Problem && e.code === 'not_authenticated' && e.status === 401)
  const s = await d.command('sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' }) // leakguard: allow (password of the synthetic seed)
  d.token = s.token
  const muster = (await d.query('mandant.liste', {})).zeilen.find((m) => m.anzeigename === 'Muster GmbH')
  assert.ok(muster)
  d.mandant = muster.mandant_id
  const journal = await d.query('journal.liste', {})
  assert.ok(journal.gesamt > 0)
  assert.equal(journal.soll, journal.haben)
})
