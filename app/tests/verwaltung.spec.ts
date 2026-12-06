// Verwaltung 1 (#134) in the browser: the tab Verwaltung of Steuern with one next step per group,
// a Bescheid with its Einspruchsfrist and comparison confirmed with "Passt", the payment plan with
// the Vorauszahlungen without amounts, the Antrag auf Dauerfristverlängerung with Kennzahl 38.
// The instance runs with its clock set to 10 March 2027. Every test runs at 390 px and at 1280 px.
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, einliefern, pdf, stepUp } from './hilfe'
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
  await expect(page.getByText(/Einspruchsfrist endet am \d\d\.\d\d\.\d{4}/)).toBeVisible()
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

  // Without a Vorauszahlungsbescheid one hint per Steuerart and year in the Fristen, kept once passed
  // (those of 2026 here): title, text, the payment plan, and the answer that there is none.
  await page.goto('/#/steuern/fristen')
  const vzb = page.locator('[data-testid^="frist-vorauszahlungsbescheid-gewerbesteuer-2026"]')
  await expect(vzb).toContainText('Vorauszahlungsbescheid Gewerbesteuer 2026')
  await expect(vzb).toContainText('Vorauszahlungsbescheid erfassen oder bestätigen, dass keiner vorliegt.')
  await expect(vzb.getByRole('link', { name: 'Vorauszahlungsbescheid Gewerbesteuer 2026' })).toHaveAttribute('href', '#/steuern/verwaltung/zahlungen')
  await vzb.getByRole('button', { name: 'Liegt keiner vor' }).click()
  await expect(page.locator('.toast')).toContainText('Notiert: kein Vorauszahlungsbescheid.')
  await page.reload()
  await expect(page.getByTestId('fristen-laedt')).toHaveCount(0)
  await expect(vzb).toHaveCount(0)
  await expect(page.locator('[data-testid^="frist-vorauszahlungsbescheid-koerperschaftsteuer-2026"]')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  // The Sondervorauszahlung and from when the Dauerfristverlängerung holds: verwaltung.rs
  // dauerfristverlaengerung_als_meldung.
  await page.goto('/#/steuern/verwaltung/antraege/dfv')
  await expect(page.getByRole('heading', { name: 'Antrag auf Dauerfristverlängerung 2027' })).toBeVisible()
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
  // The books begin in 2027: the duties of 2026 stay with their Frist, to be met outside Decuma, and
  // are asked about once (#217; the link to the year-end page: verwaltung.rs offenlegung_und_kalender).
  await expect(page.getByTestId('pflicht-offenlegung')).toContainText('außerhalb von Decuma zu erfüllen')
  await expect(page.getByTestId('frage-feststellung')).toBeVisible()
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
    ok(await api(page.request, 'commands', 'buchung.post', { date: '2026-06-30', text, rows: [{ konto: '1800', side: 'debit', amount: b }, { konto: k, side: 'credit', amount: b }], eigenbeleg: { rationale: 'synthetisch', empfaenger: 'Muster GmbH', zweck: text } }, h))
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

test('Verwaltung: Gründung mit drei Tagen; danach ein Antrag vorbereiten, freigeben, eingereicht', async ({ page }) => {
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
  // Without a transmission way: the person sends the Fragebogen in Mein ELSTER
  await expect(page.getByTestId('fb-weg')).toContainText('Übertrage die Angaben und sende ab.')
  await expect(page.getByTestId('fb-weg').getByRole('link')).toHaveAttribute('href', /alleformulare\/fsekapg$/)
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
  await expect(page.getByTestId('eb-weg')).toContainText('Mein ELSTER hat dafür kein Formular')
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
  // #199: the E-Bilanz of the Eröffnungsbilanz as a Meldung to release (bound to its hash)
  await page.getByTestId('eb-meldung').click()
  await expect(page.getByRole('heading', { name: 'E-Bilanz der Eröffnungsbilanz' })).toBeVisible()
  await expect(page.getByText('25.000,00').first()).toBeVisible()
  await expect(page.getByTestId('ebilanz-datei')).toBeVisible()
  // German labels for a founding in 2027, never the taxonomy keys (UI check train 32).
  expect(await page.locator('main').innerText()).not.toMatch(/\bbs\.(ass|eqLiab)/)
  await keinQuerscrollen(page)

  // An Antrag with the Steuernummer now in the master data.
  await page.goto('/#/steuern/verwaltung/antraege')
  await page.getByRole('link', { name: 'Sonstige Nachricht an das Finanzamt' }).first().click()
  await page.getByLabel('Betreff').fill('Rückfrage')
  await page.getByLabel('Text', { exact: true }).fill('Bitte um Rückruf.')
  await page.getByRole('button', { name: 'Antrag vorbereiten' }).click()
  await expect(page.getByTestId('antrag-felder')).toContainText('5400081508159') // leakguard: allow (amtliches Testfinanzamt)
  await expect(page.getByText(/Nicht verwenden, wenn ein Formular passt/)).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByLabel('Ich habe die Werte geprüft.').check()
  await page.getByRole('button', { name: 'Prüfen und freigeben' }).click()
  // The Freigabe needs the second factor (step-up, ADR 0036).
  await stepUp(page)
  await page.getByLabel('Transferticket').fill('et-nachricht')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByText('Die Antwort festhalten, wenn sie eintrifft')).toBeVisible()
  await keinQuerscrollen(page)
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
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
  expect((await api(page.request, 'commands', 'eroeffnungsbilanz.post', { stichtag: '2027-01-04', beleg_id: e.beleg_id, rows: [{ konto: '1800', side: 'debit', amount: '25000.00' }, { konto: '2900', side: 'credit', amount: '25000.00' }] }, h)).status).toBe(200)
  await page.goto('/#/steuern/verwaltung/gruendung')
  await expect(page.getByTestId('fb-weg')).toContainText('übermittelt den Fragebogen für dich')
  await expect(page.getByTestId('eb-weg')).toContainText('übermittelt die E-Bilanz daraus für dich')
  await keinQuerscrollen(page)
})

// An Einzelunternehmen with an EÜR draws up no Eröffnungsbilanz (vw-gruend-019): neither the step nor the form.
test('Verwaltung: Gründung eines Einzelunternehmens mit EÜR ohne Eröffnungsbilanz', async ({ page }) => {
  await konto(page)
  const r = page.request
  const m = (await api(r, 'commands', 'mandant.create', { display_name: 'Erika Muster', mandantenart: 'natuerliche_person', haushalt: false, persons: [{ first_name: 'Erika', last_name: 'Muster' }] })).body
  const h = { 'Decuma-Mandant': m.mandant_id }
  const ok = (x: { status: number; body: unknown }) => expect(x.status, JSON.stringify(x.body)).toBe(200)
  ok(await api(r, 'commands', 'betrieb.create', { name: 'Handel', person_id: m.persons[0], taetigkeitsart: 'gewerbebetrieb' }, h))
  ok(await api(r, 'commands', 'master_data.set_from', { valid_from: '2027-01-01', finanzamt_land: 'NW', gewinnermittlung: 'einnahmenueberschuss' }, h))
  ok(await api(r, 'commands', 'formation.start', { start: '2027-02-01' }, h))
  await page.goto('/#/steuern/verwaltung/gruendung')
  await expect(page.getByTestId('gruendung-schritte')).toBeVisible()
  await expect(page.getByTestId('gruendung-schritte')).not.toContainText('Eröffnungsbilanz')
  await expect(page.getByRole('heading', { name: 'Eröffnungsbilanz' })).toHaveCount(0)
  await expect(page.getByTestId('eb-form')).toHaveCount(0)
})

// #228: the statements of the estimate besides the books, typed on the screen; each one changes the
// figure (the rules: verwaltung.rs einkommensteuer_schaetzung and the case catalog vw-sch-*). Its own
// instance in a year the rule data of the Einkommensteuer cover.
const UHR26 = '2026-10-15T09:00:00Z'
const test26 = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', UHR26])
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})
test26('Verwaltung: Angaben zur Schätzung einer Person ändern die Schätzung', async ({ page }) => {
  await page.clock.setFixedTime(new Date(UHR26))
  await konto(page)
  const r = page.request
  const m = (await api(r, 'commands', 'mandant.create', { display_name: 'Erika Muster', mandantenart: 'natuerliche_person', haushalt: false, persons: [{ first_name: 'Erika', last_name: 'Muster' }] })).body
  const h = { 'Decuma-Mandant': m.mandant_id }
  const ok = (x: { status: number; body: unknown }) => expect(x.status, JSON.stringify(x.body)).toBe(200)
  const b = await api(r, 'commands', 'betrieb.create', { name: 'Handel', person_id: m.persons[0], taetigkeitsart: 'gewerbebetrieb' }, h)
  ok(b)
  ok(await api(r, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', finanzamt_land: 'NW', gewinnermittlung: 'einnahmenueberschuss' }, h))
  ok(await api(r, 'commands', 'closing.set_input', { year: 2026, schluessel: 'hebesatz', wert: { prozent: '400' } }, h))
  ok(await api(r, 'commands', 'tax_payment.set_estimate_input', { year: 2026, kind: 'forecast', betrieb_id: b.body.id, value: { profit: '60000' } }, h))
  ok(await api(r, 'commands', 'tax_payment.set_estimate_input', { year: 2026, kind: 'prepayments', value: { fixed: false } }, h))

  await page.goto('/#/steuern/verwaltung/zahlungen')
  const summe = page.getByTestId('est-summe')
  await expect(summe).toBeVisible()
  // The mandate list of a person: Einkommensteuer, never Körperschaftsteuer (#229).
  await expect(page.getByTestId('mandate')).toContainText('Einkommensteuer')
  await expect(page.getByTestId('mandate')).not.toContainText('Körperschaftsteuer')
  let vorher = await summe.innerText()
  const geaendert = async () => {
    await expect(summe).not.toHaveText(vorher)
    vorher = await summe.innerText()
  }
  const teil = async (id: string, f: (d: ReturnType<typeof page.getByTestId>) => Promise<void>) => {
    const d = page.getByTestId(id)
    if (!(await d.evaluate((e) => (e as HTMLDetailsElement).open))) await d.locator('summary').click()
    await f(d)
    await d.getByRole('button', { name: 'Speichern' }).click()
  }

  await teil('est-lohn', async (d) => {
    await d.getByLabel('Einkünfte aus dem Lohn nach Werbungskosten im Jahr').fill('20000')
    await d.getByLabel('Einbehaltene Lohnsteuer').fill('2500')
  })
  await geaendert()
  await teil('est-vorsorge', async (d) => {
    await d.getByLabel('Basis-Krankenversicherung').fill('6000')
  })
  await geaendert()
  await teil('est-kirche', async (d) => {
    await d.getByLabel('Mitglied einer Kirche, die Kirchensteuer erhebt').selectOption('true')
    await d.getByLabel('Land, in dem du wohnst').selectOption('BW')
    await d.getByLabel('Postleitzahl deines Wohnsitzes').fill('70173')
  })
  await geaendert()
  // Holdings in the Betriebsvermögen: the estimate asks instead of computing; taken back, it is there again.
  await teil('est-gewerbe', async (d) => {
    await d.getByLabel('Der Betrieb hält Beteiligungen an Kapital- oder Personengesellschaften').check()
  })
  await expect(summe).toHaveCount(0)
  await expect(page.getByText(/hält Beteiligungen an Kapital- oder Personengesellschaften: Dividenden/)).toBeVisible()
  await expect(page.getByTestId('est-gewerbe').getByLabel('Der Betrieb hält Beteiligungen an Kapital- oder Personengesellschaften')).toBeChecked()
  await teil('est-gewerbe', async (d) => {
    await d.getByLabel('Der Betrieb hält Beteiligungen an Kapital- oder Personengesellschaften').uncheck()
  })
  await expect(summe).toHaveText(vorher)
  await a11y(page)
  await keinQuerscrollen(page)
  expect(await page.locator('body').innerText()).not.toMatch(/nicht verifiziert|Steuerberater|Beratung|vorläufig/)
})
