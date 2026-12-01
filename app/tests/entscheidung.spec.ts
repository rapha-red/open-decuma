// The decision port in the browser (ADR 0045): with the decision fake of `decuma dev`, a debit
// without Beleg opens its Abgleich with the proposed answer preselected and its reason shown; the
// person still confirms. The instance of this file runs with its clock set to 20 March 2026 and
// the browser with the same day; every test runs at 390 px and at 1280 px and has its Mandant.
import { test as basis, expect, api, einliefern, konto, lesung, png } from './hilfe'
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

test('Plattformgebühr ohne Steuer: der gelesene Satz 0 beantwortet die Frage nicht, erst die Antwort bucht ihren Schlüssel', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Plattform Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  expect((await page.request.put('/dev/entscheidung', { data: { wahrscheinlichkeiten: { plattform_eu: 0.95 }, gruende: ['text'] } })).ok()).toBe(true)
  const f = (wert: string) => ({ wert, zustand: 'gelesen' })
  const a = png()
  await lesung(page.request, a, {
    belegart: f('rechnung'), aussteller: f('Beispiel Markt'), belegdatum: f('2026-03-02'), leistungsdatum: f('2026-03-02'), rechnungsnummer: f('PG-1'), brutto: f('30.00'), leistung: f('Marketplace fee'),
    issuer_ust_idnr: f('IE1234567AB'), // leakguard: allow
    zeilen: [{ netto: f('30.00'), steuersatz: f('0'), steuer: f('0.00'), brutto: f('30.00') }],
  })
  const e = await einliefern(page.request, mandant!, [a])
  const fall = async () => (await api(page.request, 'queries', 'case.get', { case_id: e.case_id }, h)).body
  await expect.poll(async () => (await fall()).state, { timeout: 20_000 }).toBe('rueckfrage')
  ok(await api(page.request, 'commands', 'question.answer', { question_id: (await fall()).questions[0].question_id, answer: 'plattform_eu' }, h))
  await page.goto(`/#/eingang/${e.case_id}`)
  const sheet = page.getByRole('dialog')
  await expect(sheet.getByTestId('nachfrage')).toBeVisible()
  await expect(sheet.getByRole('button', { name: 'Passt, buchen' })).toBeDisabled()
  await sheet.getByTestId('nachfrage').getByRole('button', { name: '19 %' }).click()
  await sheet.getByRole('button', { name: 'Passt, buchen' }).click()
  await expect.poll(async () => (await fall()).state).toBe('gebucht')
  const b = (await api(page.request, 'queries', 'buchung.get', { buchung_id: (await fall()).buchungen[0].buchung_id }, h)).body
  expect(JSON.stringify(b)).toContain('RC_EU_19')
})
