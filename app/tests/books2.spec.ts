// Books 2 in the browser: the manual way through the Offene Posten, the bank file import with the
// gap refusal and its acceptance, the Abgleich (one candidate, two Posten, a partial payment,
// "Zuordnung lösen"), Bank and mapping profiles, the Kleinunternehmer status, its Tätigkeitsbeginn and
// Verzicht, the threshold Rückfrage, and "Kein Beleg" for a Bankumsatz. The instance of this
// file runs with its clock set to 20 March 2026 and the browser with the same day, so no test
// depends on the wall clock. Every test runs at 390 px and at 1280 px; every test has its Mandant.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, pdf, einliefern, kasse } from './hilfe'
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
// Synthetic IBANs of the form the instance checks, built at runtime.
const iban = (n: number) => `DE00${String(n).padStart(18, '0')}`

/** A GmbH with Soll-Versteuerung from 2026 (or a Kleinunternehmer) and, optionally, a Bankkonto. */
async function mandant(page: Page, opts: { bank?: boolean; klein?: boolean } = {}) {
  const { mandant } = await konto(page, { mandant: 'Bank Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: !!opts.klein }, h))
  let bankkonto = ''
  if (opts.bank) {
    const k = await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: iban(1), anfangssaldo: '10000.00', eroeffnet_am: '2026-01-01' }, h)
    ok(k)
    bankkonto = k.body.bank_account_id
  }
  return { mandant: mandant!, h, bankkonto }
}

/** A Rechnung captured "noch offen": an Offener Posten. Revenue at 19 %, or an expense. */
async function rechnung(page: Page, h: H, nr: string, netto: string, aussteller: string, kategorie = 'erloes_inland_19', bezahlt = 'noch_offen') {
  const r = await erfassen(page, h, nr, netto, aussteller, kategorie, bezahlt)
  ok(r)
  return r.body.buchung_id as string
}
const erfassen = async (page: Page, h: H, nr: string, netto: string, aussteller: string, kategorie: string, bezahlt: string) => {
  const e = await einliefern(page.request, h['Decuma-Mandant'], [pdf()], 'application/pdf')
  return api(page.request, 'commands', 'buchung.record', {
    beleg_id: e.beleg_id,
    case_id: e.case_id,
    paid: bezahlt,
    belegdaten: { belegart: 'rechnung', aussteller, belegdatum: '2026-02-02', leistungsdatum: '2026-02-02', rechnungsnummer: nr, rechnung_erhalten_am: '2026-02-02', rows: [{ category: kategorie, netto }] },
  }, h)
}

/** Bankumsätze through the API, continuing the balance held. Returns their ids. */
async function liefern(page: Page, h: H, konto: string, zeilen: [string, string, string, string][]) {
  const l = await api(page.request, 'queries', 'bank_account.list', {}, h)
  const start = Number(l.body.bank_accounts.find((k: { bank_account_id: string }) => k.bank_account_id === konto).saldo.amount)
  const ende = zeilen.reduce((s, z) => s + Number(z[1]), start)
  const r = await api(page.request, 'commands', 'bank_transaction.deliver', {
    bank_account_id: konto,
    anfangssaldo: { amount: start.toFixed(2), date: zeilen[0][0] },
    endsaldo: { amount: ende.toFixed(2), date: zeilen.at(-1)![0] },
    umsaetze: zeilen.map(([buchungstag, betrag, name, verwendungszweck]) => ({ buchungstag, amount: betrag, name, verwendungszweck })),
  }, h)
  ok(r)
  return r.body.bank_transaction_ids as string[]
}

/** A CSV statement in the layout of the shipped example profile; the balance runs per row. */
function csv(start: number, zeilen: [string, number, string, string][]) {
  let saldo = start
  const de = (n: number) => n.toFixed(2).replace('.', ',')
  const rows = zeilen.map(([tag, betrag, name, zweck], i) => {
    saldo += betrag
    const d = tag.split('-').reverse().join('.')
    return [d, d, name, '', zweck, de(betrag), de(saldo), `REF-${tag}-${i}`].join(';')
  })
  return Buffer.from(['Buchungstag;Valuta;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz', ...rows, ''].join('\n'))
}

test('Der manuelle Weg allein: Rechnung "noch offen" ist ein Offener Posten, eine Zahlung von Hand gleicht ihn aus, ohne Bankdatei', async ({ page, isMobile }) => {
  const { h } = await mandant(page)
  await kasse(page.request, h)
  await rechnung(page, h, 'RE-2026-0001', '1000.00', 'Kunde Muster AG')

  await page.goto('/#/auswertungen/offene-posten')
  await expect(page.getByRole('link', { name: 'Offene Posten' })).toHaveAttribute('aria-current', 'page')
  const zeile = page.getByRole('row').filter({ hasText: 'RE-2026-0001' })
  await expect(zeile).toContainText('1.190,00 €')
  await expect(zeile).toContainText('du bekommst')
  await expect(zeile).toContainText('31 bis 60 Tage')
  await expect(page.getByTestId('summe-forderungen')).toHaveText('1.190,00 €')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  // As of a day before the Rechnung, nothing is open.
  await page.getByLabel('Stichtag').fill('2026-01-31')
  await page.getByLabel('Stichtag').dispatchEvent('change')
  await expect(page.getByTestId('summe-forderungen')).toHaveText('0,00 €')
  await page.getByLabel('Stichtag').fill('2026-03-20')
  await page.getByLabel('Stichtag').dispatchEvent('change')

  await zeile.getByRole('link').first().click()
  const sheet = page.getByRole('dialog')
  await expect(sheet.getByTestId('rest')).toHaveText('1.190,00 €')
  // Forderungsausfall behind the confirmation: the action waits for a Begründung; cancelled here.
  await sheet.getByRole('button', { name: 'Forderungsausfall buchen' }).click()
  const frage = page.getByRole('dialog', { name: '1.190,00 € als Forderungsausfall buchen?' })
  await expect(frage.getByRole('button', { name: 'Forderungsausfall buchen' })).toBeDisabled()
  await frage.getByLabel('Begründung').fill('Kunde ist nicht mehr erreichbar')
  await expect(frage.getByRole('button', { name: 'Forderungsausfall buchen' })).toBeEnabled()
  await frage.getByRole('button', { name: 'Abbrechen' }).click()
  await sheet.getByRole('button', { name: 'Zahlung erfassen' }).click()
  await expect(sheet.getByLabel('Betrag')).toHaveValue('1190,00')
  await sheet.getByLabel('Bezahlt am').fill('2026-03-18')
  await sheet.getByLabel('Wie bezahlt?').selectOption('bar')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Zahlung buchen' }).click()
  await expect(page.locator('.toast')).toContainText('Zahlung gebucht.')
  await expect(sheet.getByTestId('rest')).toHaveText('0,00 €')
  await expect(sheet).toContainText('ausgeglichen')
  await expect(sheet.getByRole('listitem').filter({ hasText: '· Bar' })).toContainText('1.190,00 €')
  await page.goto('/#/auswertungen/offene-posten')
  await expect(page.getByRole('row').filter({ hasText: 'RE-2026-0001' })).toHaveCount(0)
})

test('Import: eine Datei mit Lücke wird mit beiden Salden abgelehnt, nach der fehlenden Datei angenommen; dieselbe Datei noch einmal fügt nichts hinzu', async ({ page, isMobile }) => {
  await mandant(page, { bank: true })
  const fehlend = csv(10000, [['2026-03-02', 1000, 'Kunde Muster AG', 'RE-2026-0001']])
  const spaeter = csv(11000, [['2026-03-05', -200, 'Lieferant Muster KG', 'ER-2026-0001']])

  await page.goto('/#/ausgaben/zahlungen')
  await expect(page.getByRole('link', { name: 'Zahlungen' })).toHaveAttribute('aria-current', 'page')
  await page.getByRole('link', { name: 'Bankdatei importieren' }).first().click()
  await expect(page).toHaveURL(/#\/eingang\/import/)
  const sheet = page.getByRole('dialog', { name: 'Bankdatei importieren' })
  await expect(sheet.getByLabel('Bankkonto')).toContainText('Geschäftskonto')
  await sheet.getByTestId('bankdatei').setInputFiles({ name: 'auszug-2.csv', mimeType: 'text/csv', buffer: spaeter })
  await expect(sheet.getByTestId('import-datei')).toContainText('CSV')
  // A CSV file: its columns are recognised by the saved profile with the same headings, no question.
  await sheet.getByRole('button', { name: 'Weiter' }).click()
  await expect(sheet.getByTestId('spalten')).toContainText('Spalten erkannt, wie bei Beispielprofil (synthetisch).')
  await expect(sheet.locator('[data-testid^="frage-"]')).toHaveCount(0)
  await a11y(page)
  await sheet.getByRole('button', { name: 'Importieren' }).click()

  // the refusal: both balances with their dates, what to do, and nothing imported
  const ablehnung = sheet.getByRole('alert')
  await expect(ablehnung).toHaveAttribute('data-code', 'conflict')
  await expect(ablehnung).toContainText('11.000,00 €')
  await expect(ablehnung).toContainText('10.000,00 €')
  await expect(ablehnung).toContainText('05.03.2026')
  await expect(ablehnung).toContainText('01.01.2026')
  await expect(ablehnung.locator('.next')).toContainText('Fehlenden Kontoauszug zuerst importieren')
  await expect(sheet.getByText('Nicht importiert. Nichts aus dieser Datei wurde übernommen.')).toBeVisible()
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)

  // the missing file first, then the same file is accepted
  await sheet.getByTestId('bankdatei').setInputFiles({ name: 'auszug-1.csv', mimeType: 'text/csv', buffer: fehlend })
  await sheet.getByRole('button', { name: 'Weiter' }).click()
  await sheet.getByRole('button', { name: 'Importieren' }).click()
  await expect(sheet.getByTestId('zeilen-neu')).toHaveText('1')
  await expect(sheet.getByTestId('saldo')).toContainText('11.000,00 €')
  await sheet.getByRole('button', { name: 'Weitere Datei' }).click()
  await sheet.getByTestId('bankdatei').setInputFiles({ name: 'auszug-2.csv', mimeType: 'text/csv', buffer: spaeter })
  await sheet.getByRole('button', { name: 'Weiter' }).click()
  await sheet.getByRole('button', { name: 'Importieren' }).click()
  const ergebnis = sheet.getByTestId('import-ergebnis')
  await expect(ergebnis).toContainText('1 neuer Bankumsatz übernommen')
  await expect(sheet.getByTestId('zeilen-bekannt')).toHaveText('0')
  await expect(sheet.getByTestId('saldo')).toContainText('10.800,00 €')
  await expect(ergebnis).toContainText('Lückenlos')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)

  // the same file again adds nothing and says so
  await sheet.getByRole('button', { name: 'Weitere Datei' }).click()
  await sheet.getByTestId('bankdatei').setInputFiles({ name: 'auszug-2.csv', mimeType: 'text/csv', buffer: spaeter })
  await sheet.getByRole('button', { name: 'Weiter' }).click()
  await sheet.getByRole('button', { name: 'Importieren' }).click()
  await expect(sheet.getByTestId('zeilen-neu')).toHaveText('0')
  await expect(sheet.getByTestId('zeilen-bekannt')).toHaveText('1')
  await expect(ergebnis.locator('[data-code="zeilen_bekannt"]')).toBeVisible()

  await sheet.getByRole('link', { name: 'Zu den Zahlungen' }).click()
  await expect(page).toHaveURL(/#\/ausgaben\/zahlungen(\?sort=-posting_date)?$/)
  await expect(page.getByTestId('summe-eingang')).toHaveText('1.000,00 €')
  await expect(page.getByTestId('summe-ausgang')).toHaveText('-200,00 €')
})

test('Abgleich: den einen Kandidaten annehmen, ein Bankumsatz für zwei Posten, ein kleinerer lässt den Rest offen, Zuordnung lösen storniert und öffnet wieder', async ({ page, isMobile }) => {
  const { h, bankkonto } = await mandant(page, { bank: true })
  await rechnung(page, h, 'RE-2026-0011', '1000.00', 'Kunde Eins AG')
  await rechnung(page, h, 'RE-2026-0012', '500.00', 'Kunde Zwei AG')
  await rechnung(page, h, 'RE-2026-0013', '1000.00', 'Kunde Zwei AG')
  await rechnung(page, h, 'RE-2026-0014', '1000.00', 'Kunde Vier AG')
  const [u1, u2, u3] = await liefern(page, h, bankkonto, [
    ['2026-03-02', '1190.00', 'Kunde Eins AG', 'RE-2026-0011'],
    ['2026-03-03', '1785.00', 'Kunde Zwei AG', 'RE-2026-0012 und RE-2026-0013'],
    ['2026-03-04', '500.00', 'Kunde Vier AG', 'Teilzahlung RE-2026-0014'],
  ])

  // the list: states and "passt"
  await page.goto('/#/ausgaben/zahlungen')
  await expect(page.getByRole('row').filter({ hasText: 'Kunde Eins AG' })).toContainText('passt')
  await expect(page.getByTestId('summe-offen')).toHaveText('3.475,00 €')
  await a11y(page)

  // one candidate: preselected, "Zuordnen" at the foot
  await page.getByRole('link', { name: 'Kunde Eins AG' }).click()
  await expect(page).toHaveURL(new RegExp(`#/ausgaben/zahlungen/${u1}`))
  const sheet = page.getByRole('dialog')
  const kandidat = sheet.getByRole('checkbox', { name: /RE-2026-0011/ })
  await expect(kandidat).toBeChecked()
  await expect(sheet.getByText(/Rechnungsnummer RE-2026-0011/)).toBeVisible()
  const knopf = sheet.getByRole('button', { name: 'Zuordnen', exact: true })
  await a11y(page)
  if (isMobile) {
    // one hand: the action is in reach at the foot without scrolling, candidates are full rows
    await keinQuerscrollen(page)
    const b = (await knopf.boundingBox())!
    expect(b.y + b.height).toBeLessThanOrEqual(844)
    expect(b.y).toBeGreaterThan(844 / 2)
    expect((await sheet.locator('.kandidat').first().boundingBox())!.height).toBeGreaterThanOrEqual(44)
  }
  await knopf.click()
  await expect(page.locator('.toast')).toContainText('Zugeordnet.')
  await expect(sheet.getByRole('heading', { name: 'Zugeordnet zu' })).toBeVisible()

  // one Bankumsatz for two Posten
  await page.goto(`/#/ausgaben/zahlungen/${u2}`)
  await sheet.getByRole('checkbox', { name: /RE-2026-0012/ }).check()
  await sheet.getByRole('checkbox', { name: /RE-2026-0013/ }).check()
  await expect(sheet.getByText(/kleiner als der Rest/)).toHaveCount(0)
  await sheet.getByRole('button', { name: '2 Posten zuordnen' }).click()
  await expect(sheet.getByRole('heading', { name: 'Zugeordnet zu' })).toBeVisible()

  // smaller than the remainder: betrag_weicht_ab, the rest stays open
  await page.goto(`/#/ausgaben/zahlungen/${u3}`)
  await sheet.getByRole('checkbox', { name: /RE-2026-0014/ }).check()
  await expect(sheet.getByText('Der Bankumsatz ist 690,00 € kleiner als der Rest. Was ist mit dem Unterschied?')).toBeVisible()
  await expect(sheet.getByLabel('Rest bleibt offen')).toBeChecked()
  await expect(sheet.getByLabel('Bankgebühr')).toBeVisible()
  await expect(sheet).not.toContainText(/Skonto|Forderungsausfall|Anzahlung/)
  if (isMobile) await keinQuerscrollen(page)
  await sheet.getByRole('button', { name: 'Zuordnen', exact: true }).click()
  await expect(sheet.locator('[data-code="amount_differs"]')).toBeVisible()

  // "Zuordnung lösen": a Storno, the Posten is open again
  await page.goto(`/#/ausgaben/zahlungen/${u1}`)
  await sheet.getByRole('button', { name: 'Zuordnung lösen' }).click()
  const frage = page.getByRole('dialog', { name: 'Zuordnung lösen?' })
  await frage.getByLabel('Begründung').fill('Falsch zugeordnet')
  await a11y(page)
  await frage.getByRole('button', { name: 'Zuordnung lösen' }).click()
  await expect(page.locator('.toast')).toContainText('Zuordnung gelöst')
  await expect(sheet.getByRole('checkbox', { name: /RE-2026-0011/ })).toBeVisible()

  // the list shows the states
  await page.goto('/#/ausgaben/zahlungen?f.state=zugeordnet')
  await expect(page.getByRole('row').filter({ hasText: 'Kunde Zwei AG' })).toBeVisible()
  await expect(page.getByRole('row').filter({ hasText: 'Kunde Eins AG' })).toHaveCount(0)
})

test('Bank und Zuordnungsprofile: nur Datei-Import und API, ein Bankkonto anlegen, das Beispielprofil kopieren und die Betragsspalte ändern', async ({ page }) => {
  await mandant(page)
  await page.goto('/#/konto/unternehmen')
  await page.getByRole('link', { name: /^Bank/ }).click()
  const sheet = page.getByRole('main')
  await expect(sheet.locator('[data-weg]')).toHaveCount(2)
  await expect(sheet.locator('[data-weg="datei_import"]')).toBeVisible()
  await expect(sheet.locator('[data-weg="api"]')).toBeVisible()
  await expect(page.locator('ul:has([data-weg])')).not.toContainText(/Bankdienst|Bridge|FinTS|Schnittstelle der Bank|verbinden/i)
  await sheet.getByRole('button', { name: 'Bankkonto anlegen' }).click()
  await sheet.getByLabel('Name').fill('Tagesgeld')
  await sheet.getByLabel('IBAN').fill(iban(2))
  await sheet.getByLabel('Anfangssaldo').fill('500,00')
  await sheet.getByLabel('Ab dem Tag').fill('2026-03-01')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  await expect(sheet.getByTestId('bankkonto')).toContainText('Tagesgeld')
  await expect(sheet.getByTestId('bankkonto')).toContainText('500,00 €')

  // The mapping profiles live beside the Bankkonten (D-426 (11)), no longer in the Eingang settings.
  await page.goto('/#/konto/automatisierung/schnittstellen/bankkonto')
  const einst = page.getByRole('main')
  await einst.getByRole('button', { name: 'Kopieren Beispielprofil (synthetisch)' }).click()
  await einst.getByLabel('Profilname').fill('Muster CSV')
  await einst.getByLabel('Betrag', { exact: true }).fill('9')
  await a11y(page)
  await einst.getByRole('button', { name: 'Speichern' }).click()
  await expect(einst.getByRole('button', { name: 'Ändern Muster CSV' })).toBeVisible()
  await einst.getByRole('button', { name: 'Entfernen Muster CSV' }).click()
  await expect(page.locator('.toast')).toContainText('Zuordnung entfernt')
  await expect(einst.getByRole('button', { name: 'Ändern Muster CSV' })).toHaveCount(0)
  await page.goto('/#/eingang/einstellungen')
  await expect(page.getByRole('dialog', { name: 'Einstellungen' })).not.toContainText('Zuordnungsprofile')
})

test('Kleinunternehmer: Karte und Fragebogen zeigen Status und Folgen, Steuern zeigt keine Voranmeldung; der Fragebogen nimmt den Beginn der Tätigkeit und den Verzicht ab diesem Tag', async ({ page }) => {
  const { h } = await mandant(page, { klein: true })
  await page.goto('/#/konto/unternehmen')
  const status = page.getByTestId('kleinunternehmer')
  await expect(status).toContainText('Kleinunternehmer im Jahr 2026')
  await expect(status.getByTestId('gesamtumsatz')).toContainText('0,00 € von 100.000,00 €')
  await expect(status).toContainText('Keine Voranmeldung')
  await a11y(page)
  await page.goto('/#/konto/unternehmen/ust')
  await expect(page.getByRole('dialog').getByTestId('kleinunternehmer')).toContainText('Kein Vorsteuerabzug')

  await page.goto('/#/steuern/fristen')
  await expect(page.getByTestId('kleinunternehmer')).toContainText('Keine Voranmeldung')
  await expect(page.locator('[data-testid^="frist-ustva"]')).toHaveCount(0)
  await page.goto('/#/steuern/meldungen')
  await expect(page.locator('[data-testid^="zeile-ustva"]')).toHaveCount(0)
  await a11y(page)

  await page.goto('/#/konto/unternehmen/ust')
  const sheet = page.getByRole('dialog')
  await sheet.getByLabel('Beginn der Tätigkeit').fill('2026-03-02')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.locator('.toast')).toContainText('Gespeichert')
  await expect
    .poll(async () => {
      const st = (await api(page.request, 'queries', 'kleinunternehmer.status', {}, h)).body
      return [st.taetigkeit_beginn, st.gesamtumsatz.grenze_art]
    })
    .toEqual(['2026-03-02', 'gruendungsjahr'])

  await page.goto('/#/konto/unternehmen/ust')
  await sheet.getByRole('radio', { name: 'Ja' }).check()
  await sheet.getByRole('checkbox', { name: /Verzicht auf die Kleinunternehmerregelung/ }).check()
  await sheet.getByLabel('Gilt ab').fill('2026-03-02')
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  // The toast of the first save may still show: wait for the stored state itself.
  await expect
    .poll(async () => {
      const nach = (await api(page.request, 'queries', 'kleinunternehmer.status', {}, h)).body
      return [nach.kleinunternehmer, nach.wechsel, nach.verzicht]
    })
    .toEqual([false, null, { from_year: 2026, widerruf_ab_jahr: 2031 }])
})

test('Kleinunternehmer-Grenze: die Zahlung über der Grenze stellt die Rückfrage, "Regelbesteuerung" hält den Wechsel fest', async ({ page }) => {
  const { h } = await mandant(page, { klein: true })
  // An older business: without a stated Beginn this turnover would ask for the date first.
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2020-01-01', taetigkeit_beginn: true }, h))
  await kasse(page.request, h)
  ok(await erfassen(page, h, 'RE-2026-0101', '95000.00', 'Kunde Muster AG', 'erloes_kleinunternehmer', 'bank'))
  const id = await rechnung(page, h, 'RE-2026-0102', '10000.00', 'Kunde Muster AG', 'erloes_kleinunternehmer')

  // the payment by hand that crosses the limit
  await page.goto(`/#/auswertungen/offene-posten/${id}`)
  const sheet = page.getByRole('dialog')
  await sheet.getByRole('button', { name: 'Zahlung erfassen' }).click()
  await sheet.getByLabel('Bezahlt am').fill('2026-03-18')
  await sheet.getByLabel('Wie bezahlt?').selectOption('bar')
  await sheet.getByRole('button', { name: 'Zahlung buchen' }).click()
  await expect(sheet).toContainText('über der Grenze von 100.000,00 €')

  const eingang = (await api(page.request, 'queries', 'inbox.list', { filter: { state: ['rueckfrage'] } }, h)).body
  await page.goto(`/#/eingang/${eingang.rows[0].case_id}`)
  await a11y(page)
  await page.getByRole('button', { name: 'Grenze überschritten: ab diesem Umsatz gilt die Regelbesteuerung' }).click()
  await expect(page.getByRole('button', { name: /Grenze überschritten/ })).toHaveCount(0)
  await page.goto('/#/konto/unternehmen')
  await expect(page.getByTestId('kleinunternehmer')).toContainText('Regelbesteuerung seit 18.03.2026')
})

test('Bankumsatz ohne Beleg: "Kein Beleg" lehnt einen Vorsteuer-Schlüssel ab und schreibt den Eigenbeleg', async ({ page }) => {
  const { h, bankkonto } = await mandant(page, { bank: true })
  const [u] = await liefern(page, h, bankkonto, [['2026-03-02', '-50.00', 'Musterbank', 'Kontoführung Februar']])
  const a = (await api(page.request, 'queries', 'bank_transaction.get', { umsatz_id: u }, h)).body
  // from the Vorgang in the Eingang to its Abgleich
  await page.goto(`/#/eingang/${a.case_id}`)
  await page.getByRole('link', { name: 'Im Abgleich beantworten' }).click()
  await expect(page).toHaveURL(new RegExp(`#/ausgaben/zahlungen/${u}`))
  const sheet = page.getByRole('dialog')
  await sheet.getByRole('button', { name: 'Kein Beleg (Eigenbeleg mit Begründung)' }).click()
  await sheet.getByLabel('Kategorie').selectOption('telefon_internet')
  if (await sheet.getByLabel('Steuersatz').count()) await sheet.getByLabel('Steuersatz').selectOption('19')
  // prefilled from the bank line; the reason stays the person's
  await expect(sheet.getByLabel('Wer hat das Geld erhalten?')).toHaveValue('Musterbank')
  await expect(sheet.getByLabel('Wofür?')).toHaveValue('Kontoführung Februar')
  await expect(sheet.getByLabel('Warum gibt es keinen Beleg?')).toHaveValue('')
  await sheet.getByLabel('Warum gibt es keinen Beleg?').fill('Die Bank stellt keine Rechnung aus')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  await expect(sheet.locator('.refusal[data-code="validation"]')).toContainText('VST_KEINE')
  await sheet.getByLabel('Kategorie').selectOption('bankgebuehren')
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.locator('.toast')).toContainText('Gebucht.')
})

// Books input (prototype alignment, package B): the Eingang puts what waits first, a Vorgang is
// named by its subject and books in its own sheet, the Zahlungen say how many Bankumsätze are not
// matched and lead to the oldest.
test('Eingang: Rückfrage vor Neu vor Gebucht; das Blatt trägt den Namen und den Betrag des Gegenstands; ein neuer Beleg wird im Blatt gebucht', async ({ page, isMobile }) => {
  const { mandant: m, h, bankkonto } = await mandant(page, { bank: true })
  const kat = (await api(page.request, 'queries', 'category.list', { date: '2026-03-20', direction: 'ausgabe' })).body.entries.find((x: { steuerschluessel: object }) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))
  // booked first, then a Beleg nobody read yet, then a payment without a Beleg
  const e = await einliefern(page.request, m, [pdf()], 'application/pdf')
  ok(await api(page.request, 'commands', 'buchung.record', { beleg_id: e.beleg_id, case_id: e.case_id, paid: 'noch_offen', belegdaten: { belegart: 'rechnung', aussteller: 'Papier Muster KG', belegdatum: '2026-03-02', leistungsdatum: '2026-03-02', rechnungsnummer: 'PM-1', rows: [{ category: kat.schluessel, netto: '100.00' }] } }, h))
  const neu = await einliefern(page.request, m, [pdf()], 'application/pdf')
  await liefern(page, h, bankkonto, [['2026-03-10', '-50.00', 'Musterbank', 'Kontoführung']])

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
})

test('Zahlungen: das Banner zählt die nicht abgeglichenen Bankumsätze und führt zum ältesten; die Liste beginnt mit dem neuesten', async ({ page, isMobile }) => {
  const { h, bankkonto } = await mandant(page, { bank: true })
  await liefern(page, h, bankkonto, [['2026-02-27', '-10.00', 'Alte Bank', 'Kontoführung'], ['2026-03-12', '-20.00', 'Neue Bank', 'Kontoführung']])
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

// Rechnungseingang beim Nacherfassen (#141; kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag
// des Rechnungsbesitzes beim Nacherfassen", Nr. 2): the list shows each Beleg under the period that
// results; one day is changed on its own, the rest is confirmed with one click. With the setting
// "Rechnungen liegen mir in der Regel am Rechnungsdatum vor" off (Nr. 7: on, nothing is asked).
test('Eingang: nachträglich hochgeladene Rechnungen stehen unter ihrem Zeitraum; ein Tag wird geändert, der Rest mit einem Klick bestätigt', async ({ page, isMobile }) => {
  const { mandant: m, h } = await mandant(page)
  ok(await api(page.request, 'commands', 'inbox.set_settings', { invoice_held_from_invoice_date: false }, h))
  for (const [nr, d] of [['RB-1', '2026-01-12'], ['RB-2', '2026-01-26'], ['RB-3', '2026-02-09']]) {
    const e = await einliefern(page.request, m, [pdf()], 'application/pdf')
    ok(await api(page.request, 'commands', 'beleg_data.correct', { beleg_id: e.beleg_id, belegdaten: { belegart: 'rechnung', issuer: 'Muster Software Ltd', rechnungsnummer: nr, belegdatum: d, leistungsdatum: d, rows: [{ category: 'buerobedarf', netto: '100.00', steuersatz: '19' }] } }, h))
  }
  await page.goto('/#/eingang')
  const karte = page.getByTestId('rechnungsbesitz')
  // collapsed: one line, no confirmation while the rows are hidden
  await expect(karte).toContainText('3 Rechnungen, nachträglich hochgeladen')
  await expect(karte).toContainText('Januar 2026: 2 · Februar 2026: 1')
  await expect(karte.getByRole('button', { name: 'Alle bestätigen' })).toHaveCount(0)
  await karte.getByRole('button', { name: 'Ansehen und bestätigen' }).click()
  await expect(karte.getByRole('heading', { level: 3 })).toHaveText(['Januar 2026 · 2 Belege', 'Februar 2026 · 1 Beleg'])
  await expect(karte.getByRole('listitem')).toHaveCount(3)
  await expect(karte.getByRole('button', { name: 'Alle bestätigen' })).toBeVisible()
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  // RB-2 reached the Unternehmer only in March: its own day, its own period
  await karte.getByRole('button', { name: /Tag ändern .*RB-2/ }).click()
  await karte.getByLabel('Rechnung erhalten am').fill('2026-03-02')
  await karte.getByRole('button', { name: 'Diesen Tag bestätigen' }).click()
  await expect(page.locator('.toast')).toContainText('Die Vorsteuer zählt im Zeitraum März 2026.')
  await expect(karte.getByRole('heading', { level: 3 })).toHaveText(['Januar 2026 · 1 Beleg', 'Februar 2026 · 1 Beleg'])
  await karte.getByRole('button', { name: 'Alle bestätigen' }).click()
  await expect(karte).toBeHidden()
  expect((await api(page.request, 'queries', 'invoice_receipt.pending', {}, h)).body.belege).toEqual([])
})

// The setting on (Nr. 7): a Rechnung caught up later books with its invoice date, a one-time notice
// on the Eingang names the setting, and the Beleg shows its day of receipt with "Tag ändern".
test('Eingang: Rechnungsdatum als Eingangstag nach der Einstellung, Hinweis einmal, Zeile am Beleg', async ({ page, isMobile }) => {
  const { mandant: m, h } = await mandant(page)
  const e = await einliefern(page.request, m, [pdf()], 'application/pdf')
  ok(await api(page.request, 'commands', 'buchung.record', { beleg_id: e.beleg_id, paid: 'noch_offen', belegdaten: { belegart: 'rechnung', issuer: 'Muster Software Ltd', rechnungsnummer: 'RS-1', belegdatum: '2026-01-12', leistungsdatum: '2026-01-12', rows: [{ category: 'buerobedarf', netto: '100.00', steuersatz: '19' }] } }, h))
  await page.goto('/#/eingang')
  const hinweis = page.getByTestId('besitz-hinweis')
  await expect(hinweis).toContainText('Später hochgeladene Rechnungen zählen ab ihrem Rechnungsdatum.')
  await expect(page.getByTestId('rechnungsbesitz')).toHaveCount(0)
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
  await hinweis.getByRole('button', { name: 'Verstanden' }).click()
  await expect(hinweis).toBeHidden()
  await page.goto(`/#/eingang/${e.case_id}`)
  await expect(page.getByTestId('eingangstag')).toContainText('Eingangstag: Rechnungsdatum (nach deiner Einstellung) · Zeitraum Januar 2026')
  await expect(page.getByTestId('eingangstag').getByRole('button', { name: 'Tag ändern' })).toBeVisible()
})
