// The Einkommensteuererklärung on the way eric (flag eric, the ERiC fake of `decuma dev`): a Spende
// without its recipient keeps "Direkt an ELSTER" closed and the Freigabe says in German what is
// missing and where; answering the recipient in the interview opens the way.
import { test as basis, expect, api, konto, faktorAn, PASSWORT } from './hilfe'
import { starte } from './instanz'

const UHR = '2026-03-02T09:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', UHR], { DECUMA_FLAGS: 'eric' })
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

test('Spende: ohne Empfänger bleibt „Direkt an ELSTER“ zu und sagt, wo es fehlt; mit Empfänger ist der Weg offen @desktop', async ({ page }) => {
  await konto(page)
  const r = page.request
  const m = await api(r, 'commands', 'mandant.create', { display_name: 'Max', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Max', last_name: 'Mustermann' }] })
  ok(m)
  const h = { 'Decuma-Mandant': m.body.mandant_id }
  const p = (await api(r, 'queries', 'mandant.get', {}, h)).body.persons[0].id
  // Official test numbers (ERiC Entwicklerhandbuch 6.5.1, 6.5.2) and a synthetic IBAN, built so no such number stands here.
  for (const [n, x] of [
    ['master_data.set', { steuernummer: '9198' + '011310010', street: 'Musterweg 1', postal_code: '12345', city: 'Musterstadt' }],
    ['tax_return.create', { year: 2025 }],
    ['private.set_master_record', { kind: 'person', bezug: p, werte: { identifikationsnummer: '0' + '1234567888', geburtsdatum: '1985-03-01', iban: 'DE02' + '120300000000202051' } }],
    ['input.set', { year: 2025, kind: 'lohnsteuerbescheinigung', bezug: p, werte: { bruttoarbeitslohn: '48000.00', lohnsteuer: '7000.00', steuerklasse: 'I' } }],
    ['input.set', { year: 2025, kind: 'arbeit', bezug: p, werte: { entfernung_km: 12, arbeitstage: 180, workplace: '12345 Musterstadt, Werkstraße 1' } }],
    ['input.set', { year: 2025, kind: 'aufwand', werte: { art: 'spende', betrag: '100.00' } }],
  ] as const)
    ok(await api(r, 'commands', n, x, h))
  await faktorAn(r)
  // The Belegabruf (#54) in the Abschlussprüfung: off without a stored certificate, on with it.
  await page.goto('/#/startseite')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), m.body.mandant_id)
  const abrufen = page.getByTestId('abruf').getByRole('button', { name: 'Abrufen' })
  await page.goto('/#/privat/est/pruefung')
  await expect(abrufen).toBeDisabled()
  await expect(page.getByTestId('abruf-ohne-zertifikat')).toContainText('ELSTER-Zertifikat')
  const p12 = Buffer.concat([Buffer.from([0x30, 0x82, 0x01, 0x00]), Buffer.alloc(256, 'muster-zertifikat')])
  ok(await api(r, 'commands', 'elster.certificate_set', { content: p12.toString('base64'), pin: 'pin-48151623', password: PASSWORT, notice_acknowledged: true }, h))
  await page.goto('/#/startseite')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), m.body.mandant_id)

  const eric = page.locator('input[name="weg"][value="eric"]')
  await page.goto('/#/privat/est/pruefung')
  await expect(abrufen).toBeEnabled()
  await expect(page.getByTestId('abruf-ohne-zertifikat')).toHaveCount(0)
  await page.goto('/#/steuern/est-2025/freigabe')
  await expect(eric).toBeDisabled()
  await expect(page.getByTestId('eric-weg')).toContainText('Es fehlt, wer die Spende bekommen hat')
  await expect(page.getByTestId('eric-weg')).toContainText('Einkommensteuererklärung > Spenden und Kirchensteuer')

  await page.goto('/#/privat/est/spenden')
  const inland = page.getByRole('radio', { name: 'Eine gemeinnützige Einrichtung in Deutschland' })
  await inland.check()
  await expect(inland).toBeChecked()
  await expect.poll(async () => (await api(r, 'queries', 'tax_return.get', { year: 2025 }, h)).body.angaben.find((a: { werte: { art?: string } }) => a.werte.art === 'spende').werte.recipient).toBe('germany')

  await page.goto('/#/steuern/est-2025/freigabe')
  await expect(eric).toBeEnabled()
  await expect(page.getByTestId('eric-weg')).not.toContainText('fehlt')
})
