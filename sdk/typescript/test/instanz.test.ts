// SPDX-License-Identifier: Apache-2.0
// Against a running instance with the Muster GmbH seed (scripts/sdk.sh test starts one): DECUMA_URL=... npm test
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { Decuma, Problem, verifyWebhook } from '../src/index.ts'

const url = process.env.DECUMA_URL
if (!url) throw new Error('DECUMA_URL of an instance started with decuma dev --seed muster-gmbh')

test('sign in, read, and a refusal as Problem', async () => {
  const d = new Decuma(url)
  await assert.rejects(d.query('mandant.list', {}), (e: unknown) => e instanceof Problem && e.code === 'not_authenticated' && e.status === 401)
  const s = await d.command('session.sign_in', { email: 'erika.muster@example.com', password: 'muster-password-2026' }) // leakguard: allow (password of the synthetic seed)
  d.token = s.token
  const muster = (await d.query('mandant.list', {})).rows.find((m) => m.anzeigename === 'Muster GmbH')
  assert.ok(muster)
  d.mandant = muster.mandant_id
  const journal = await d.query('journal.list', {})
  assert.ok(journal.gesamt > 0)
  assert.equal(journal.soll, journal.haben)
})

test('paging, a file by its path', async () => {
  const d = await new Decuma(url).signIn('erika.muster@example.com', 'muster-password-2026') // leakguard: allow (password of the synthetic seed)
  d.mandant = (await d.query('mandant.list', {})).rows[0].mandant_id
  // Small pages give every row once, in the order of one big page.
  const alle = await d.query('journal.list', { pro_seite: 500 })
  const nummern: number[] = []
  for await (const b of d.rows('journal.list', { pro_seite: 7 })) nummern.push(b.nummer)
  assert.deepEqual(nummern, alle.rows.map((b) => b.nummer))
  assert.equal(nummern.length, alle.gesamt)
  // A file by its path: stored unchanged, the media type from the extension.
  const path = join(mkdtempSync(join(tmpdir(), 'decuma-')), 'beleg.pdf')
  writeFileSync(path, '%PDF-1.4\nsynthetic\n')
  const { hash } = await d.uploadPath(path)
  assert.equal(await (await d.file(hash)).text(), '%PDF-1.4\nsynthetic\n')
  await assert.rejects(d.uploadPath(join(tmpdir(), 'beleg.xyz')), /no media type/)
})

test('verifyWebhook', async () => {
  // t=1700000000 and the HMAC-SHA256 of "<t>.<body>" under the secret, computed with openssl.
  const body = '{"id":"6f1c2f0e-3f0a-4a5e-9d56-0a1a2b3c4d5e","type":"reading.usage","at":"2026-01-20T10:00:00Z","data":{"pages":3}}'
  const kopf = 't=1700000000,v1=d3dce255bccbe67fb18c15621146ae58d854d91b4a822c6f9c7fd843819e2037'
  const e = await verifyWebhook('whsec_test', kopf, body, { now: 1700000100 })
  assert.deepEqual([e.type, e.data], ['reading.usage', { pages: 3 }])
  await assert.rejects(verifyWebhook('whsec_anders', kopf, body, { now: 1700000100 }), /mismatch/)
  await assert.rejects(verifyWebhook('whsec_test', kopf, body + ' ', { now: 1700000100 }), /mismatch/)
  await assert.rejects(verifyWebhook('whsec_test', kopf, body, { now: 1700000301 }), /tolerance/)
  await assert.rejects(verifyWebhook('whsec_test', 'v1=00', body, { now: 1700000100 }), /unreadable/)
})

test('the agent example runs and asserts its own outcomes', () => {
  // It signs in as the Inhaber, runs the loop with the key of the seed (DECUMA_API_KEY) and stops at needs_human.
  const out = execFileSync(process.execPath, [join(import.meta.dirname, '../examples/agent.ts')], { env: process.env, encoding: 'utf8' })
  assert.match(out, /agent example: ok/)
})
