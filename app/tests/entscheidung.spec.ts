// The decision port in the browser (ADR 0045): with the decision fake of `decuma dev`, a debit
// without Beleg opens its Abgleich with the proposed answer preselected and its reason shown; the
// person still confirms. The instance of this file runs with its clock set to 20 March 2026 and
// the browser with the same day; every test runs at 390 px and at 1280 px and has its Mandant.
import { test as basis, expect, api, konto } from './hilfe'
import { starte } from './instanz'

const UHR = '2026-03-20T09:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', UHR], { DECUMA_DECISION: 'fake', DECUMA_DECISION_THRESHOLD: '0.8' })
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})
test.beforeEach(async ({ page }) => page.clock.setFixedTime(new Date(UHR)))

test('Bankumsatz ohne Beleg: die vorgeschlagene Antwort ist vorausgewählt und nennt ihren Grund', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Entscheidung Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  const k = await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: `DE00${'7'.padStart(18, '0')}`, anfangssaldo: '1000.00', eroeffnet_am: '2026-01-01' }, h)
  ok(k)
  expect((await page.request.put('/dev/entscheidung', { data: { wahrscheinlichkeiten: { versicherung: 0.95 }, gruende: ['gegenpartei', 'text'] } })).ok()).toBe(true)
  const r = await api(page.request, 'commands', 'bank_transaction.deliver', {
    bank_account_id: k.body.bank_account_id,
    anfangssaldo: { amount: '1000.00', date: '2026-03-02' },
    endsaldo: { amount: '911.00', date: '2026-03-02' },
    umsaetze: [{ buchungstag: '2026-03-02', amount: '-89.00', name: 'Muster Versicherung AG', verwendungszweck: 'Betriebshaftpflicht 2026' }],
  }, h)
  ok(r)
  const u = r.body.bank_transaction_ids[0]
  await expect.poll(async () => (await api(page.request, 'queries', 'bank_transaction.get', { umsatz_id: u }, h)).body.question?.proposal?.answer).toBe('kein_beleg')
  await page.goto(`/#/ausgaben/zahlungen/${u}`)
  const sheet = page.getByRole('dialog')
  await expect(sheet.getByTestId('vorschlag-grund')).toContainText('Versicherung für den Betrieb (vorgeschlagen anhand von Empfänger und Verwendungszweck)')
  await expect(sheet.getByLabel('Kategorie')).toHaveValue('versicherung')
})
