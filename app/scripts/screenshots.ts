// The README screenshots (docs/assets/ustva.png, uebersicht.png), by `scripts/screenshots.sh`.
// A throwaway `decuma dev` with the Muster GmbH seed; then, through the API as a person would, a
// December with turnover and an expense, and the Meldungen the seed leaves open (its test states)
// released and transmitted by hand. At the clock of 5 January 2027 the Voranmeldung December
// waits for its Freigabe and no Frist is overdue. 1440x900 at device scale 2, light (the app has
// one theme).
import { chromium } from '@playwright/test'
import { createHmac } from 'node:crypto'
import { resolve } from 'node:path'
import { starte } from '../tests/instanz.ts'

const OUT = resolve(import.meta.dirname, '../../docs/assets')
const PASSWORT = 'muster-passwort-2026' // synthetic seed password, leakguard: allow

/** RFC 6238 code (SHA-1, 30 s, 6 digits) for a base32 secret at a time. */
function totp(geheimnis: string, zeit: number) {
  const a = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  const bits = [...geheimnis.replace(/=+$/, '').toUpperCase()].map((c) => a.indexOf(c).toString(2).padStart(5, '0')).join('')
  const key = Buffer.from(bits.match(/.{8}/g)!.map((b) => parseInt(b, 2)))
  const n = Buffer.alloc(8)
  n.writeBigUInt64BE(BigInt(Math.floor(zeit / 30_000)))
  const h = createHmac('sha1', key).update(n).digest()
  const o = h[h.length - 1] & 0xf
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000).padStart(6, '0')
}

const { url, stop } = await starte(['--clock', '2026-12-20T09:00:00Z'])
const browser = await chromium.launch()
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, locale: 'de-DE', timezoneId: 'Europe/Berlin', reducedMotion: 'reduce', baseURL: url })
  const r = page.request
  let mandant = ''
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const api = async (kind: 'commands' | 'queries', name: string, payload: unknown = {}, rationale?: string): Promise<any> => {
    const res = await r.post(`/v1/${kind}/${name}`, { headers: { 'X-Decuma-Client': 'web', ...(mandant ? { 'Decuma-Mandant': mandant } : {}) }, data: { payload, ...(rationale ? { rationale } : {}) } })
    if (!res.ok()) throw new Error(`${name}: ${res.status()} ${await res.text()}`)
    return res.json()
  }
  const uhr = async (time: string) => {
    if (!(await r.put('/dev/clock', { data: { time } })).ok()) throw new Error('clock')
  }
  await api('commands', 'session.sign_in', { email: 'erika.muster@example.com', password: PASSWORT })
  mandant = (await api('queries', 'mandant.list')).rows.find((m: { display_name: string }) => m.display_name === 'Muster GmbH').mandant_id

  // December: three invoices (Inland, EU, Drittland) and an office supplies invoice.
  const produkt = (await api('queries', 'product.list')).rows.find((p: { name: string }) => p.name === 'Beratung').product_id
  const partner = new Map<string, string>((await api('queries', 'business_partner.list')).rows.map((p: { name: string; business_partner_id: string }) => [p.name, p.business_partner_id]))
  for (const [kunde, stunden] of [['Beispiel AG', '12'], ['Exemple SARL', '8'], ['Example Inc.', '5']]) {
    const d = await api('commands', 'invoice.create_draft', { customer_id: partner.get(kunde), leistungsdatum: '2026-12-10', line_items: [{ product_id: produkt, quantity: stunden }] })
    await api('commands', 'invoice.issue', { invoice_id: d.invoice_id })
  }
  const pdf = Buffer.from('%PDF-1.4\n% Muster GmbH, synthetischer Beleg: Bueromaterial Dezember\n%%EOF\n').toString('base64')
  const { hash } = await api('commands', 'file.store', { media_type: 'application/pdf', content: pdf })
  const { beleg_id } = await api('commands', 'beleg.deliver', { pages: [hash], channel: 'app' })
  await api('commands', 'buchung.record', {
    beleg_id,
    belegdaten: { belegart: 'rechnung', issuer: 'Büro Muster KG', belegdatum: '2026-12-10', leistungsdatum: '2026-12-10', rechnungsnummer: 'BM-2026-12', rows: [{ category: 'buerobedarf', netto: '160.00', steuersatz: '19' }], brutto: '190.40' },
    paid: 'bank',
  })

  // The Meldungen the seed leaves open, released (second factor first) and transmitted by hand.
  const { secret } = await api('commands', 'account.second_factor.set_up', { password: PASSWORT })
  await api('commands', 'account.second_factor.confirm', { code: totp(secret, Date.parse('2026-12-20T09:00:00Z')) })
  for (const m of ['ustva-2026-04', 'ustva-2026-06']) {
    const g = await api('queries', 'filing.get', { meldung: m })
    await api('commands', 'filing.release', { meldung: m, hash: g.stand_hash, werte: g.stand.werte, checked: true })
    await api('commands', 'filing.transmit', { meldung: m, weg: 'von_hand' })
    await api('commands', 'filing.mark_as_transmitted', { meldung: m, transferticket: `et-muster-${m.slice(6)}` })
  }
  await api('commands', 'master_data.set', { ust_idnr: 'DE000000003' }, 'Bestätigung des Bundeszentralamts für Steuern') // synthetic, leakguard: allow
  const q3 = await api('queries', 'zusammenfassende_meldung.get', { meldung: 'zm-2026-Q3' })
  await api('commands', 'zusammenfassende_meldung.release', { meldung: 'zm-2026-Q3', hash: q3.stand_hash, checked: true })
  await api('commands', 'zusammenfassende_meldung.transmit', { meldung: 'zm-2026-Q3', weg: 'von_hand' })
  await api('commands', 'zusammenfassende_meldung.mark_as_transmitted', { meldung: 'zm-2026-Q3', transferticket: 'et-muster-zm-2026-q3' })
  await api('commands', 'zusammenfassende_meldung.record_external', { meldung: 'zm-2026-Q1', transmitted_on: '2026-04-24', transferticket: 'et-muster-zm-2026-q1', rows: [] }, 'In Mein ELSTER abgegeben')

  // 5 January 2027: the Voranmeldung December is ready for its Freigabe.
  await uhr('2027-01-05T09:00:00Z')
  await api('commands', 'session.sign_in', { email: 'erika.muster@example.com', password: PASSWORT, code: totp(secret, Date.parse('2027-01-05T09:00:00Z')) })

  // Notifications the clock produced are read, so the bell shows only what is new.
  const shot = async (hash: string, file: string, ready: string) => {
    await page.goto(`/#/${hash}`)
    await page.locator(ready).first().waitFor()
    await api('commands', 'notification.mark_read', {})
    await page.reload()
    await page.locator(ready).first().waitFor()
    await page.getByText(/wird geladen|werden geladen/i).waitFor({ state: 'detached' })
    await page.evaluate(() => document.fonts.ready)
    await page.screenshot({ path: `${OUT}/${file}`, animations: 'disabled', caret: 'hide' })
    console.log(`wrote docs/assets/${file}`)
  }
  await shot('steuern/ustva-2026-12', 'ustva.png', 'text=Voranmeldung Dezember 2026')
  await shot('startseite', 'uebersicht.png', '[data-testid="start-frist"]')
} finally {
  await browser.close()
  await stop()
}
