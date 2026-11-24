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
  ok(await api(page.request, 'commands', 'sitzung.anmelden', { email, passwort: PASSWORT }))
  await page.goto(ziel)
}

test('Wiederkehrend: drei Intervalle ergeben drei erwartete Ausgaben ohne Buchung; eine Zahlung mit Lieferant und Betrag erfüllt eine, ohne doppelt zu buchen', async ({ page, isMobile }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  await page.clock.setFixedTime(new Date(START))
  const { email, mandant } = await konto(page, { mandant: 'Fixkosten Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'stammdaten.setzen', { steuernummer: 'Muster-Steuernummer' }, h))
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'geschaeftspartner.anlegen', { rollen: ['lieferant'], name: 'Muster Leasing GmbH', strasse: 'Leasingweg 1', plz: '12345', ort: 'Musterstadt' }, h))
  const bank = await api(page.request, 'commands', 'bankkonto.anlegen', { name: 'Konto', iban: `DE00${'1'.padStart(18, '0')}`, anfangssaldo: '5000.00', eroeffnet_am: '2026-01-01' }, h)
  ok(bank)

  await page.goto('/#/ausgaben/wiederkehrend')
  await expect(page.getByRole('link', { name: 'Wiederkehrend' })).toHaveAttribute('aria-current', 'page')
  const form = page.getByRole('form', { name: 'Wiederkehrende Ausgabe anlegen' })
  await form.getByLabel('Lieferant').selectOption({ label: 'Muster Leasing GmbH' })
  await form.getByLabel('Kategorie').selectOption({ label: 'Miete mit ausgewiesener Umsatzsteuer' })
  await form.getByLabel('Betrag je Rate (brutto)').fill('1.190,00')
  await form.getByLabel('Entgelt laut Vertrag').fill('1.000,00')
  await form.getByLabel('Umsatzsteuer laut Vertrag').fill('190,00')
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
  const fix = (await api(page.request, 'queries', 'fixkosten.liste', {}, h)).body.zeilen[0]
  expect(fix.laeufe.map((l: { zustand: string }) => l.zustand)).toEqual(['erwartet', 'erwartet', 'erwartet'])
  const journal = async () => (await api(page.request, 'queries', 'journal.liste', {}, h)).body.gesamt
  expect(await journal()).toBe(0)
  await expect(zeile.getByRole('cell').nth(4)).toHaveText('3')

  ok(await api(page.request, 'commands', 'bankumsaetze.einliefern', {
    bankkonto_id: bank.body.bankkonto_id,
    anfangssaldo: { betrag: '5000.00', datum: '2026-03-02' },
    endsaldo: { betrag: '3810.00', datum: '2026-03-02' },
    umsaetze: [{ buchungstag: '2026-03-02', betrag: '-1190.00', name: 'Muster Leasing GmbH', verwendungszweck: 'Dauerauftrag V-0001' }],
  }, h))
  await page.reload()
  await expect(zeile.getByRole('cell').nth(4)).toHaveText('2')
  expect(await journal()).toBe(1)
  ok(await api(page.request, 'commands', 'bankumsaetze.passende_zuordnen', {}, h))
  expect(await journal()).toBe(1)
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
})
