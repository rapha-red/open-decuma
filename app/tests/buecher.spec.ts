// Books input in the browser (prototype alignment, package B): the Eingang puts what waits first,
// a Vorgang is named by its subject and books in its own sheet, the Zahlungen say how many
// Bankumsätze are not matched and lead to the oldest. The instance runs with its clock set; every
// test runs at 390 px and at 1280 px and has its own Mandant.
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, pdf, einliefern } from './hilfe'
import { starte } from './instanz'

const UHR = '2026-03-20T09:00:00Z'
const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', UHR])
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})
test.beforeEach(async ({ page }) => page.clock.setFixedTime(new Date(UHR)))

type H = Record<string, string>
const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

async function mandant(page: import('@playwright/test').Page) {
  const { mandant } = await konto(page, { mandant: 'Eingang Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  const k = await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: `DE00${'1'.padStart(18, '0')}`, anfangssaldo: '10000.00', eroeffnet_am: '2026-01-01' }, h)
  ok(k)
  return { mandant: mandant!, h, bankkonto: k.body.bank_account_id as string }
}

/** Debits without a Beleg or a Posten: Rückfragen. */
async function umsaetze(page: import('@playwright/test').Page, h: H, konto: string, zeilen: [string, string, string][]) {
  const ende = zeilen.reduce((x, z) => x + Number(z[1]), 10000)
  const r = await api(page.request, 'commands', 'bank_transaction.deliver', {
    bank_account_id: konto,
    anfangssaldo: { amount: '10000.00', date: zeilen[0][0] },
    endsaldo: { amount: ende.toFixed(2), date: zeilen.at(-1)![0] },
    umsaetze: zeilen.map(([buchungstag, betrag, name]) => ({ buchungstag, amount: betrag, name, verwendungszweck: 'Kontoführung' })),
  }, h)
  ok(r)
}

test('Eingang: Rückfrage vor Neu vor Gebucht; das Blatt trägt den Namen und den Betrag des Gegenstands; ein neuer Beleg wird im Blatt gebucht', async ({ page, isMobile }) => {
  const { mandant: m, h, bankkonto } = await mandant(page)
  const kat = (await api(page.request, 'queries', 'category.list', { date: '2026-03-20', direction: 'ausgabe' })).body.eintraege.find((x: { steuerschluessel: object }) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))
  // booked first, then a Beleg nobody read yet, then a payment without a Beleg
  const e = await einliefern(page.request, m, [pdf()], 'application/pdf')
  ok(await api(page.request, 'commands', 'buchung.record', { beleg_id: e.beleg_id, case_id: e.case_id, paid: 'noch_offen', belegdaten: { belegart: 'rechnung', aussteller: 'Papier Muster KG', belegdatum: '2026-03-02', leistungsdatum: '2026-03-02', rechnungsnummer: 'PM-1', rows: [{ category: kat.schluessel, netto: '100.00' }] } }, h))
  const neu = await einliefern(page.request, m, [pdf()], 'application/pdf')
  await umsaetze(page, h, bankkonto, [['2026-03-10', '-50.00', 'Musterbank']])

  await page.goto('/#/eingang')
  const zeilen = page.getByRole('table', { name: 'Eingang' }).locator('tbody tr')
  await expect(zeilen).toHaveCount(3)
  await expect(zeilen.nth(0)).toContainText('Musterbank')
  await expect(zeilen.nth(1)).toContainText('Beleg vom')
  await expect(zeilen.nth(2)).toContainText('Papier Muster KG')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)

  // the Rückfrage: named by who was paid, with the amount big
  await zeilen.nth(0).getByRole('link').first().click()
  const blatt = page.getByRole('dialog', { name: 'Musterbank' })
  await expect(blatt.getByTestId('vorgang-betrag')).toHaveText('-50,00 €')
  await expect(blatt).toContainText('10.03.2026')
  await a11y(page)
  await blatt.getByRole('button', { name: 'Schließen' }).click()

  // the new Beleg: amount, rate and Kategorie in the sheet, "Buchen" in its foot
  await page.goto(`/#/eingang/${neu.case_id}`)
  const s = page.getByRole('dialog')
  await expect(s.getByRole('button', { name: 'Buchen' })).toBeDisabled()
  await expect(s.getByLabel('Belegdatum')).toHaveValue('')
  await s.getByLabel('Belegdatum').fill('2026-03-18')
  await s.getByLabel('Leistungsdatum').fill('2026-03-18')
  await s.getByLabel('Kategorie').first().selectOption({ label: kat.satz })
  await s.getByLabel('Betrag brutto').first().fill('11,90')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  await s.getByRole('button', { name: 'Buchen' }).click()
  await expect(page.locator('.toast')).toContainText('Gebucht.')
  const l = await api(page.request, 'queries', 'journal.list', {}, h)
  expect(l.body.total).toBe(2)
})

test('Zahlungen: das Banner zählt die nicht abgeglichenen Bankumsätze und führt zum ältesten; die Liste beginnt mit dem neuesten', async ({ page, isMobile }) => {
  const { h, bankkonto } = await mandant(page)
  await umsaetze(page, h, bankkonto, [['2026-02-27', '-10.00', 'Alte Bank'], ['2026-03-12', '-20.00', 'Neue Bank']])
  await page.goto('/#/ausgaben/zahlungen')
  const banner = page.getByTestId('offene')
  await expect(banner).toContainText('2 Bankumsätze sind noch nicht abgeglichen')
  await expect(page.getByRole('table', { name: 'Zahlungen' }).locator('tbody tr').first()).toContainText('Neue Bank')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  await banner.getByRole('link', { name: 'Abgleichen' }).click()
  await expect(page.getByRole('dialog', { name: 'Alte Bank' })).toBeVisible()
  // the header action of Ausgaben is the upload of a Beleg
  await page.goto('/#/ausgaben/kasse')
  await expect(page.getByRole('link', { name: 'Beleg hochladen' })).toBeVisible()
})
