// Fixkosten in the browser, following the prototype route #/ausgaben/wiederkehrend: a recurring
// expense from a contract is added on the screen; with the clock moved over three intervals three
// expected expenses exist and nothing is booked; a Bankumsatz with the Lieferant and the amount
// completes one without booking it twice. The instance runs with its clock set; every test sets it
// again (and the browser's). Every test runs at 390 px and at 1280 px.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, pdf, PASSWORT } from './hilfe'
import { starte } from './instanz'

const START = '2026-03-01T08:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', START])
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

async function uhr(page: Page, email: string, zeit: string, ziel: string) {
  await page.goto('about:blank')
  expect((await page.request.put('/dev/clock', { data: { time: zeit } })).status()).toBe(200)
  await page.clock.setFixedTime(new Date(zeit))
  ok(await api(page.request, 'commands', 'session.sign_in', { email, password: PASSWORT }))
  await page.goto(ziel)
}

test('Wiederkehrend: drei Intervalle ergeben drei erwartete Ausgaben ohne Buchung; eine Zahlung mit Lieferant und Betrag erfüllt eine, ohne doppelt zu buchen', async ({ page, isMobile }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  await page.clock.setFixedTime(new Date(START))
  const { email, mandant } = await konto(page, { mandant: 'Fixkosten Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'master_data.set', { steuernummer: 'Muster-Steuernummer' }, h))
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'business_partner.create', { roles: ['lieferant'], name: 'Muster Leasing GmbH', street: 'Leasingweg 1', postal_code: '12345', city: 'Musterstadt' }, h))
  const bank = await api(page.request, 'commands', 'bank_account.create', { name: 'Konto', iban: `DE00${'1'.padStart(18, '0')}`, anfangssaldo: '5000.00', eroeffnet_am: '2026-01-01' }, h)
  ok(bank)

  await page.goto('/#/ausgaben/wiederkehrend')
  await expect(page.getByRole('link', { name: 'Wiederkehrend' })).toHaveAttribute('aria-current', 'page')
  const form = page.getByRole('form', { name: 'Wiederkehrende Ausgabe anlegen' })
  await form.getByLabel('Lieferant', { exact: true }).selectOption({ label: 'Muster Leasing GmbH' })
  await form.getByLabel('Kategorie', { exact: true }).selectOption({ label: 'Miete mit ausgewiesener Umsatzsteuer' })
  await form.getByLabel('Betrag je Rate (brutto)').fill('1.190,00')
  await form.getByLabel('Entgelt laut Vertrag').fill('1.000,00')
  await form.getByLabel('Umsatzsteuer laut Vertrag').fill('190,00')
  await form.getByLabel('Steuersatz laut Vertrag (Prozent)').fill('19')
  await expect(form.getByLabel('Anschrift des Lieferanten')).toHaveValue('Leasingweg 1, 12345 Musterstadt')
  await form.getByLabel('Steuernummer oder USt-IdNr. des Lieferanten').fill('Muster-Steuernummer-L')
  await form.getByLabel('Dein Name im Vertrag').fill('Fixkosten Muster GmbH')
  await form.getByLabel('Deine Anschrift im Vertrag').fill('Musterstraße 1, 12345 Musterstadt')
  await form.getByLabel('Vertragsnummer').fill('V-0001')
  await form.getByLabel('Gegenstand des Vertrags').fill('Leasing eines Kopiergeräts')
  await form.getByRole('radio', { name: 'Nein' }).check()
  await form.getByLabel('Erste Rate am').fill('2026-03-01')
  await form.getByLabel('Vertrag', { exact: true }).setInputFiles({ name: 'vertrag.pdf', mimeType: 'application/pdf', buffer: pdf() })
  await form.getByLabel('Vertrag vom').fill('2026-02-10')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  await form.getByRole('button', { name: 'Wiederkehrende Ausgabe anlegen' }).click()
  const zeile = page.getByRole('row').filter({ hasText: 'Muster Leasing GmbH' })
  await expect(zeile).toContainText('1.190,00 €')

  await page.request.post('/dev/takt')
  await uhr(page, email, '2026-05-01T09:00:00Z', '/#/ausgaben/wiederkehrend')
  await page.request.post('/dev/takt')
  await page.reload()
  const fix = (await api(page.request, 'queries', 'recurring_expense.list', {}, h)).body.rows[0]
  expect(fix.laeufe.map((l: { state: string }) => l.state)).toEqual(['erwartet', 'erwartet', 'erwartet'])
  const journal = async () => (await api(page.request, 'queries', 'journal.list', {}, h)).body.total
  expect(await journal()).toBe(0)
  await expect(zeile.getByRole('cell').nth(4)).toHaveText('3')

  ok(await api(page.request, 'commands', 'bank_transaction.deliver', {
    bank_account_id: bank.body.bank_account_id,
    anfangssaldo: { amount: '5000.00', date: '2026-03-02' },
    endsaldo: { amount: '3810.00', date: '2026-03-02' },
    umsaetze: [{ buchungstag: '2026-03-02', amount: '-1190.00', name: 'Muster Leasing GmbH', verwendungszweck: 'Dauerauftrag V-0001' }],
  }, h))
  await page.reload()
  await expect(zeile.getByRole('cell').nth(4)).toHaveText('2')
  expect(await journal()).toBe(1)
  ok(await api(page.request, 'commands', 'bank_transaction.assign_matching', {}, h))
  expect(await journal()).toBe(1)
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)

  // Another amount: nothing is linked; the Rückfrage of the Vorgang offers three answers.
  ok(await api(page.request, 'commands', 'bank_transaction.deliver', {
    bank_account_id: bank.body.bank_account_id,
    anfangssaldo: { amount: '3810.00', date: '2026-04-02' },
    endsaldo: { amount: '2501.00', date: '2026-04-02' },
    umsaetze: [{ buchungstag: '2026-04-02', amount: '-1309.00', name: 'Muster Leasing GmbH', verwendungszweck: 'V-0001 April' }],
  }, h))
  expect(await journal()).toBe(1)
  const eingang = (await api(page.request, 'queries', 'inbox.list', {}, h)).body.rows as { case_id: string; zeile?: string; question?: string }[]
  const v = eingang.find((z) => JSON.stringify(z).includes('1309'))!
  await page.goto(`/#/eingang/${v.case_id}`)
  const frage = page.getByRole('group', { name: 'Nächster Schritt' })
  await expect(frage).toContainText('weicht vom Vertrag ab')
  await expect(frage.getByRole('button', { name: 'Gehört nicht zur Serie' })).toBeVisible()
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  await frage.getByRole('button', { name: 'Einmalige Abweichung' }).click()
  await expect.poll(journal).toBe(2)
})
