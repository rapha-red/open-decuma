// Verwaltung 1 (#134) in the browser: the tab Verwaltung of Steuern with one next step per group,
// a Bescheid with its Einspruchsfrist and comparison confirmed with "Passt", the payment plan with
// the Vorauszahlungen without amounts, the Antrag auf Dauerfristverlängerung with Kennzahl 38.
// The instance runs with its clock set to 10 March 2027. Every test runs at 390 px and at 1280 px.
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, einliefern, pdf } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-03-10T09:00:00Z'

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

test('Verwaltung: Bescheid prüfen, Zahlungen, Dauerfristverlängerung', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Verwaltung Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false, finanzamt_land: 'NW' }, h))
  const b = await api(page.request, 'commands', 'bescheid.record', {
    steuerart: 'koerperschaftsteuer', year: 2026, kind: 'jahresbescheid', date: '2027-03-01', bekanntgabeweg: 'post',
    angaben: { rows: { koerperschaftsteuer: '9318.00' }, erklaert: { koerperschaftsteuer: '9018.00' } },
  }, h)
  ok(b)

  await page.goto('/#/steuern/verwaltung')
  await expect(page.getByText('1 Bescheid zu prüfen')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  await page.getByRole('link', { name: 'Post vom Finanzamt' }).first().click()
  await page.getByRole('link', { name: /Körperschaftsteuer 2026/ }).click()
  await expect(page.getByText('Einspruchsfrist endet am 05.04.2027')).toBeVisible()
  await expect(page.getByRole('table', { name: 'Vergleich mit deinen Werten' })).toContainText('300,00')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Passt' }).click()
  await expect(page.getByRole('button', { name: 'Passt' })).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Einspruch vorbereiten' })).toBeVisible()
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung/)
  await page.getByRole('button', { name: 'Einspruch vorbereiten' }).click()
  await page.getByLabel('Begründung').fill('Die Zeile weicht von der Erklärung ab.')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByRole('button', { name: 'Prüfen und freigeben' })).toBeVisible()
  await expect(page.getByTestId('antrag-felder')).toContainText('Die Zeile weicht von der Erklärung ab.')
  await keinQuerscrollen(page)

  await page.goto('/#/steuern/verwaltung/zahlungen')
  await expect(page.getByTestId('zahlung-vz-gewerbesteuer-2027-2')).toContainText('18.05.2027')
  await expect(page.getByTestId('zahlung-vz-gewerbesteuer-2027-2')).toContainText('Betrag folgt mit dem Vorauszahlungsbescheid')
  await keinQuerscrollen(page)

  for (let m = 1; m <= 12; m++) {
    ok(await api(page.request, 'commands', 'filing.record_external', { meldung: `ustva-2026-${String(m).padStart(2, '0')}`, transmitted_on: '2027-01-11', transferticket: `et-${m}`, werte: { '83': m === 3 ? '35416.00' : '0.00' } }, h))
  }
  await page.goto('/#/steuern/verwaltung/antraege/dfv')
  await expect(page.getByRole('heading', { name: 'Antrag auf Dauerfristverlängerung 2027' })).toBeVisible()
  // On 10.03.2027 January is due already: it holds from February, filed by today.
  await expect(page.getByTestId('kz38')).toContainText('3.220')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Verwaltung: Zahlung buchen und abgleichen, weitere Pflichten', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Verwaltung Zwei GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false, finanzamt_land: 'NW' }, h))
  ok(await api(page.request, 'commands', 'master_data.set', { steuernummer: 'Muster-Steuernummer' }, h))
  const bk = await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: 'DE00' + '42'.padStart(18, '0'), anfangssaldo: '0.00', eroeffnet_am: '2026-01-01' }, h)
  ok(bk)
  ok(await api(page.request, 'commands', 'filing.record_external', { meldung: 'ustva-2026-12', transmitted_on: '2027-01-08', transferticket: 'et-1', werte: { '83': '1234.00' } }, h))
  const id = (bk.body as { bank_account_id: string }).bank_account_id
  ok(await api(page.request, 'commands', 'bank_transaction.deliver', { bank_account_id: id, anfangssaldo: { amount: '0.00', date: '2027-01-11' }, endsaldo: { amount: '-1234.00', date: '2027-01-11' }, umsaetze: [{ buchungstag: '2027-01-11', amount: '-1234.00', name: 'Finanzamt', verwendungszweck: 'Muster-Steuernummer USt 12/2026' }] }, h))

  await page.goto('/#/steuern/verwaltung/zahlungen?f.zustand=alle')
  const zeile = page.getByTestId('zahlung-ustva-2026-12')
  await zeile.getByRole('button', { name: 'Mit Bankumsatz abgleichen' }).click()
  await zeile.getByRole('button', { name: 'Mit Bankumsatz abgleichen' }).click()
  await expect(zeile).toContainText('mit Bankumsatz abgeglichen')
  await a11y(page)
  await keinQuerscrollen(page)

  ok(await api(page.request, 'commands', 'obligation.set_inputs', { versicherte_beschaeftigte_vorjahr: true }, h))
  await page.goto('/#/steuern/verwaltung')
  const ln = page.getByTestId('pflicht-lohnnachweis')
  await expect(ln).toContainText('16.02.2027')
  await ln.getByRole('button', { name: 'Betrifft mich nicht' }).click()
  await ln.getByLabel('Warum nicht?').fill('Keine Beschäftigten mehr')
  await ln.getByRole('button', { name: 'Speichern' }).click()
  await expect(ln).toContainText('Betrifft dich nicht: Keine Beschäftigten mehr')
  await ln.getByRole('button', { name: 'Wieder aufnehmen' }).click()
  await expect(ln.getByRole('button', { name: 'Betrifft mich nicht' })).toBeVisible()
  await expect(page.getByTestId('pflicht-offenlegung').getByRole('link', { name: 'Öffnen' })).toHaveAttribute('href', '#/steuern/jahresabschluss/2026')
  await a11y(page)
  await keinQuerscrollen(page)
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
})

test('Verwaltung: Ausschüttung prüfen, beschließen, unterschreiben, buchen', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Ausschüttung Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false, finanzamt_land: 'NW' }, h))
  ok(await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: 'DE00' + '43'.padStart(18, '0'), anfangssaldo: '0.00', eroeffnet_am: '2026-01-01' }, h))
  for (const [k, b, text] of [['2900', '25000.00', 'Stammkapital'], ['2970', '10000.00', 'Gewinnvortrag'], ['7100', '42194.01', 'Zinserträge']]) {
    ok(await api(page.request, 'commands', 'buchung.post', { date: '2026-06-30', text, rows: [{ konto: '1800', seite: 'soll', amount: b }, { konto: k, seite: 'haben', amount: b }], eigenbeleg: { rationale: 'synthetisch', empfaenger: 'Muster GmbH', zweck: text } }, h))
  }
  await page.goto('/#/steuern/verwaltung/ausschuettung')
  await expect(page.getByTestId('aus-rahmen')).toContainText('52.194,01')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByLabel('Betrag').fill('40000.00')
  await page.getByLabel(/^Gesellschafter/).fill('Martin Muster')
  await page.getByRole('button', { name: 'Beschluss vorbereiten' }).click()
  await expect(page.getByTestId('beschluss-text')).toContainText('werden 40.000,00 Euro an den Gesellschafter ausgeschüttet')
  await page.getByLabel('Unterschriebener Beschluss').setInputFiles({ name: 'beschluss.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4\n% unterschrieben\n%%EOF\n') })
  await page.getByRole('button', { name: 'Beschluss gefasst und unterschrieben' }).click()
  await page.getByRole('button', { name: 'Ausschüttung buchen' }).click()
  await expect(page.getByText('Kapitalertragsteuer-Anmeldung zum Tag des Zuflusses abgeben')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
})

test('Verwaltung: Antrag vorbereiten, freigeben, eingereicht', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Antrag Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  expect((await api(page.request, 'commands', 'master_data.set', { steuernummer: 'Muster-Steuernummer' }, h)).status).toBe(200)
  await page.goto('/#/steuern/verwaltung/antraege')
  await page.getByRole('link', { name: 'Sonstige Nachricht an das Finanzamt' }).first().click()
  await page.getByLabel('Betreff').fill('Rückfrage')
  await page.getByLabel('Text', { exact: true }).fill('Bitte um Rückruf.')
  await page.getByRole('button', { name: 'Antrag vorbereiten' }).click()
  await expect(page.getByTestId('antrag-felder')).toContainText('Muster-Steuernummer')
  await expect(page.getByText(/Nicht verwenden, wenn ein Formular passt/)).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByLabel('Ich habe die Werte geprüft.').check()
  await page.getByRole('button', { name: 'Prüfen und freigeben' }).click()
  await page.getByLabel('Transferticket').fill('et-nachricht')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByText('Die Antwort festhalten, wenn sie eintrifft')).toBeVisible()
  await keinQuerscrollen(page)
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
})

test('Verwaltung: Gründung mit drei Tagen', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Neu Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  await page.goto('/#/steuern/verwaltung/gruendung')
  await page.getByLabel('Beurkundung').fill('2027-01-04')
  await page.getByLabel('Eintragung im Handelsregister').fill('2027-01-25')
  await page.getByLabel('Beginn der Tätigkeit').fill('2027-02-01')
  await page.getByRole('button', { name: 'Speichern' }).click()
  // asked first how the activity began (vw-gruend-005)
  await expect(page.getByTestId('vaz-grund')).toContainText('Wie hat die Tätigkeit begonnen')
  await page.getByLabel('Wie hat die Tätigkeit begonnen?').selectOption('new')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByTestId('gruendung-schritte')).toContainText('erste Voranmeldung für Februar 2027')
  await expect(page.getByTestId('gruendung-schritte')).toContainText('04.02.2027')
  // the Voranmeldungszeitraum is proposed and written only by the confirmation
  await page.getByRole('button', { name: 'monatlich ab 01.02.2027 bestätigen' }).click()
  await expect(page.getByText('In deinen Stammdaten: monatlich')).toBeVisible()
  // the Fragebogen in the sections of the form, nothing chosen for the person
  await page.getByLabel('Art der Tätigkeit').fill('Softwareentwicklung')
  await page.getByRole('button', { name: 'Fragebogen vorbereiten' }).click()
  await expect(page.getByText('Nicht in dieser Vorbereitung')).toBeVisible()
  await expect(page.getByText('Umsatzsteuer-Identifikationsnummer beantragen · Noch nicht gewählt')).toBeVisible()
  await expect(page.getByText('Inhalt prüfen und freigeben')).toBeVisible()
  // D-300 without a transmission way: the person sends the Fragebogen in Mein ELSTER
  await expect(page.getByTestId('fb-weg')).toContainText('Übertrage die Angaben und sende ab.')
  // the Eröffnungsbilanz: booked from the form (founding document uploaded there), shown as PDF and E-Bilanz file
  await expect(page.getByTestId('eroeffnungsbilanz-keine')).toBeVisible()
  const eb = page.getByTestId('eb-form')
  await eb.getByLabel('Stichtag').fill('2027-01-04')
  await eb.getByLabel('oder hochladen').setInputFiles({ name: 'gruendung.pdf', mimeType: 'application/pdf', buffer: pdf() })
  await eb.getByLabel('Konto').nth(0).fill('1800')
  await eb.getByLabel('Betrag').nth(0).fill('25000,00')
  await eb.getByLabel('Konto').nth(1).fill('2900')
  await expect(eb.getByRole('button', { name: 'Eröffnungsbilanz buchen' })).toBeDisabled()
  await eb.getByLabel('Betrag').nth(1).fill('25000,00')
  await eb.getByRole('button', { name: 'Eröffnungsbilanz buchen' }).click()
  await expect(page.getByTestId('eb-pdf')).toBeVisible()
  // without a Steuernummer no file yet: the refusal stands beside the button (ja-ebilanz-040)
  await page.reload()
  await page.getByTestId('eb-xbrl').click()
  await expect(page.locator('#eb-fehler')).toContainText('Nach Erhalt der Steuernummer übermitteln')
  ok(await api(page.request, 'commands', 'master_data.set', { steuernummer: '5400081508159', street: 'Musterstraße 1', postal_code: '12345', city: 'Musterstadt' }, h)) // leakguard: allow (amtliches Testfinanzamt)
  await page.reload()
  await expect(page.getByTestId('eroeffnungsbilanz')).toContainText('25.000,00')
  await expect(page.getByTestId('eb-weg')).toContainText('das Senden folgt, wenn der Weg über ERiC verfügbar ist')
  await page.getByLabel('Form').selectOption('kleinst')
  await expect(page.getByTestId('eroeffnungsbilanz')).toContainText('Umlaufvermögen')
  let dl = page.waitForEvent('download')
  await page.getByTestId('eb-pdf').click()
  expect((await dl).suggestedFilename()).toMatch(/\.pdf$/)
  dl = page.waitForEvent('download')
  await page.getByTestId('eb-xbrl').click()
  expect((await dl).suggestedFilename()).toBe('ebilanz-eroeffnungsbilanz-2027-01-04.xml')
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Verwaltung: Gründung mit Übermittlungsweg (Flag eric): Decuma übermittelt für dich', async ({ page }) => {
  // Both reads of the flags: the installation's before sign-in, the caller's after it.
  await page.route(/\/v1\/queries\/(installation|access)\.flags$/, async (route) => {
    const res = await route.fetch()
    const flags = (await res.json()) as { name: string; on: boolean }[]
    await route.fulfill({ response: res, json: flags.map((f) => (f.name === 'eric' ? { ...f, on: true } : f)) })
  })
  const { mandant } = await konto(page, { mandant: 'Flag Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  expect((await api(page.request, 'commands', 'formation.start', { beurkundung: '2027-01-04' }, h)).status).toBe(200)
  const e = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  expect((await api(page.request, 'commands', 'eroeffnungsbilanz.post', { stichtag: '2027-01-04', beleg_id: e.beleg_id, rows: [{ konto: '1800', seite: 'soll', amount: '25000.00' }, { konto: '2900', seite: 'haben', amount: '25000.00' }] }, h)).status).toBe(200)
  await page.goto('/#/steuern/verwaltung/gruendung')
  await expect(page.getByTestId('fb-weg')).toContainText('übermittelt den Fragebogen für dich')
  await expect(page.getByTestId('eb-weg')).toContainText('übermittelt die E-Bilanz daraus für dich')
  await keinQuerscrollen(page)
})
