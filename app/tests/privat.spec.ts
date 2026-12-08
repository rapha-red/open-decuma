// Privat 1: the Einkommensteuererklärung of a household in the browser. The base household of the
// worked example typed through the interview, the result "Einfach" and "Im Detail", the Belege by
// kind, the Freigabe of the joint Erklärung with the input sheet and the Transferticket, Konto >
// Haushalt, the entry forms of Anlage V, R and G; German and English, at 390 and 1280 px (the two
// projects).
import { test, expect, a11y, api, konto, keinQuerscrollen, lesung, png, stepUp } from './hilfe'
import type { Page } from '@playwright/test'

/** A household Mandant with the master data of the worked example; returns its header. */
async function haushalt(page: Page) {
  await konto(page)
  const m = await api(page.request, 'commands', 'mandant.create', { display_name: 'Muster-Haushalt', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Max', last_name: 'Mustermann' }, { first_name: 'Erika', last_name: 'Mustermann' }] })
  const h = { 'Decuma-Mandant': m.body.mandant_id }
  const info = (await api(page.request, 'queries', 'mandant.get', {}, h)).body
  const [max, erika] = info.persons.map((p: { id: string }) => p.id)
  for (const [n, p] of [
    ['tax_return.create', { year: 2025 }],
    ['private.set_master_record', { kind: 'ehe', werte: { verheiratet_am: '2010-06-01' } }],
    ['private.set_master_record', { kind: 'person', bezug: max, werte: { identifikationsnummer: 'IDNR-MUSTER-A' } }], // leakguard: allow
    ['private.set_master_record', { kind: 'person', bezug: erika, werte: { identifikationsnummer: 'IDNR-MUSTER-B' } }], // leakguard: allow
    ['private.set_master_record', { kind: 'kind', werte: { name: 'Kind Mustermann', monate: 12 } }],
  ] as const) expect((await api(page.request, 'commands', n, p, h)).status, n).toBe(200)
  await page.goto('/#/startseite')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), m.body.mandant_id)
  // The household is known once its own navigation shows; before that /belege is the business
  // Belege screen and redirects away (the flake of the Belege test).
  await expect(page.locator('a[href="#/privat/est/ergebnis"]').first()).toBeAttached()
  return { h, max, erika }
}

async function feld(page: Page, label: RegExp, wert: string) {
  const f = page.getByRole('textbox', { name: label })
  await f.fill(wert)
  await f.press('Tab')
  await expect(page.getByRole('textbox', { name: label })).toHaveValue(new RegExp(wert.replace('.', '\\.') + ',00$'))
}

test('Interview: der getippte Basis-Haushalt endet bei der Erstattung des Rechenbeispiels; Ergebnis, Belege, Freigabe', async ({ page, isMobile }) => {
  test.setTimeout(180_000)
  const { h } = await haushalt(page)
  await page.goto('/#/privat/est/personen')
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Wer gibt die Erklärung ab?')
  await expect(page.getByRole('radio', { name: /Zusammenveranlagung/ })).toBeChecked()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Weiter' }).click()

  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Was steht auf euren Lohnsteuerbescheinigungen?')
  const lsb = { Max: ['60000', '10000', '5580', '5580', '4800', '1100', '780'], Erika: ['36000', '4500', '3348', '3348', '2900', '650', '470'] }
  for (const [name, w] of Object.entries(lsb)) {
    const nr = ['3 · Bruttoarbeitslohn', '4 · Einbehaltene Lohnsteuer', '22a', '23a', '25', '26', '27']
    for (const [i, n] of nr.entries()) await feld(page, new RegExp(`^Nr\\. ${n}.* ${name} Mustermann$`), w[i])
  }
  await a11y(page)
  await page.getByRole('button', { name: 'Weiter' }).click()

  await expect(page).toHaveURL(/#\/privat\/est\/wege$/)
  for (const [label, w] of [[/^Einfache Entfernung.* Max/, '30'], [/^Arbeitstage im Betrieb Max/, '150'], [/^Tage ausschließlich im Homeoffice Max/, '70'], [/^Einfache Entfernung.* Erika/, '8'], [/^Arbeitstage im Betrieb Erika/, '200']] as const) {
    const f = page.getByRole('spinbutton', { name: label })
    await f.fill(w)
    await f.press('Tab')
    await expect(page.getByRole('spinbutton', { name: label })).toHaveValue(w)
  }
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page).toHaveURL(/arbeitsmittel$/)
  for (const [label, w] of [[/^Arbeitsmittel und Fachliteratur Max/, '200'], [/^Fortbildung Max/, '500'], [/^Kontoführung Max/, '16'], [/^Kontoführung Erika/, '16']] as const) await feld(page, label, w)
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page).toHaveURL(/vorsorge$/)
  await feld(page, /^Weitere Versicherungen/, '100')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page).toHaveURL(/kinder$/)
  await feld(page, /^Kinderbetreuung/, '3000')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await feld(page, /^Spenden und Mitgliedsbeiträge/, '500')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await feld(page, /^Haushaltsnahe Dienstleistungen/, '500')
  await feld(page, /^Handwerker, Arbeitskosten/, '1000')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await feld(page, /^Krankheitskosten/, '1500')
  await expect(page.getByTestId('dieser')).toBeVisible()
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Hattet ihr Zinsen, Dividenden oder Gewinne aus Wertpapieren?')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Stimmt alles?')
  // the estimate beside the fields: the Erstattung of the worked example (kb beispiel-muster-haushalt-2025.md)
  await expect(page.getByTestId('schaetzung')).toHaveText('2.904,00 €')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Ergebnis ansehen' }).click()

  // Einfach: one sentence, one figure above the fold, four lines that open one level
  await expect(page).toHaveURL(/#\/privat\/est\/ergebnis$/)
  await expect(page.getByTestId('satz')).toContainText('Ihr bekommt voraussichtlich 2.904,00 € zurück.')
  await expect(page.getByTestId('satz')).toBeInViewport()
  await expect(page.locator('.kurz > li')).toHaveCount(4)
  await expect(page.getByTestId('schema')).toHaveCount(0)
  expect(await page.locator('main').innerText()).not.toMatch(/§|Zeile \d/)
  await a11y(page)
  await keinQuerscrollen(page)
  // Im Detail: the scheme as a tree with norm and source as a link, the comparison and the open points
  await page.getByRole('button', { name: 'Im Detail' }).click()
  await page.getByRole('button', { name: 'Alle aufklappen' }).click()
  const baum = page.getByTestId('schema')
  await expect(baum).toContainText('Zu versteuerndes Einkommen')
  // a source names its document; no link while the public knowledge base does not publish it
  await expect(baum.getByText(/Überblick und Veranlagung/).first()).toBeVisible()
  await expect(page.locator('#vergleich')).toContainText('249,00 €')
  await a11y(page)
  await keinQuerscrollen(page)

  // Belege: kinds with "n von m da", a missing Lohnsteuerbescheinigung, an upload filed and linked
  await page.goto('/#/belege')
  const lsbGruppe = page.locator('[data-art="lohnsteuerbescheinigung"]')
  await expect(lsbGruppe).toContainText('0 von 2 da')
  await lsbGruppe.locator('input[type=file]').first().setInputFiles({ name: 'lsb.png', mimeType: 'image/png', buffer: png() })
  await expect(lsbGruppe).toContainText('1 von 2 da')
  await a11y(page)
  await keinQuerscrollen(page)
  await lsbGruppe.getByRole('link', { name: 'Ansehen' }).click()
  await expect(page.getByRole('dialog')).toContainText('Lohnsteuerbescheinigung')
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()

  // Freigabe of the joint Erklärung: values with the hash, the estimate, the open points, both Personen
  const e = (await api(page.request, 'queries', 'tax_return.get', { year: 2025 }, h)).body
  for (const a of e.abschnitte) await api(page.request, 'commands', 'tax_return.set_section', { year: 2025, abschnitt: a.abschnitt, done: true }, h)
  await page.goto('/#/steuern/est-2025/freigabe')
  await expect(page.getByTestId('hash')).toBeVisible()
  await expect(page.getByTestId('haftung')).toContainText('§ 44 Abs. 1 AO')
  await expect(page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' })).toBeDisabled()
  const gelesen = page.getByLabel('Ich habe die offenen Punkte gelesen und gebe trotzdem frei.')
  if (await gelesen.count()) await gelesen.check()
  await page.getByLabel(/Wir geben gemeinsam frei/).check()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' }).click()
  // the Freigabe is a critical Command: without a second factor the shared step-up sheet sets it up here
  await stepUp(page)
  await expect(page.getByTestId('eingabeblatt')).toContainText('Bruttoarbeitslohn')
  await a11y(page)
  await page.getByLabel('Transferticket').fill('et-muster-0001')
  await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
  await expect(page.getByTestId('transferticket')).toHaveText('et-muster-0001')
  await expect(page.getByRole('heading', { name: 'Wie es weitergeht' })).toBeVisible()
  // after a reload the screen reads Transferticket, time and the next steps from est.get_filing
  await page.reload()
  await expect(page.getByTestId('transferticket')).toHaveText('et-muster-0001')
  await expect(page.getByRole('heading', { name: 'Wie es weitergeht' })).toBeVisible()
  // Startseite after filing: the next step says so, the Frist of the Antrag stands as one line
  await page.goto('/#/startseite')
  await expect(page.locator('.naechster')).toContainText('abgegeben')
  await expect(page.getByTestId('est-frist')).toContainText('31.12.2029')
  if (!isMobile) await a11y(page)
})

test('Situation bei 390 px: eine Frage nach der anderen ohne Querscrollen; Fortschritt und Schrittleiste zählen dieselben Abschnitte', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 })
  await konto(page)
  const m = await api(page.request, 'commands', 'mandant.create', { display_name: 'Muster-Single', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Max', last_name: 'Mustermann' }] })
  expect((await api(page.request, 'commands', 'tax_return.create', { year: 2025 }, { 'Decuma-Mandant': m.body.mandant_id })).status).toBe(200)
  await page.goto('/#/startseite')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), m.body.mandant_id)
  await expect(page.locator('a[href="#/privat/est/ergebnis"]').first()).toBeAttached()
  await page.goto('/#/privat/est/personen')
  // the progress bar counts the steps the bar shows
  const gleich = async () => {
    const n = await page.locator('nav.schritte a').count()
    await expect(page.getByRole('progressbar')).toHaveAttribute('aria-valuemax', String(n))
    await expect(page.getByRole('progressbar')).toHaveAttribute('aria-label', new RegExp(`^0 von ${n} `))
  }
  await gleich()
  const frage = page.getByTestId('frage')
  await expect(frage.getByRole('heading')).toHaveText('Wie ist dein Familienstand?')
  await keinQuerscrollen(page)
  await frage.getByRole('button', { name: /^ledig/ }).click()
  await expect(frage.getByRole('heading')).toHaveText('Welche Einkünfte hatte Max im Jahr?')
  await keinQuerscrollen(page)
  await frage.getByText('Arbeitnehmer', { exact: true }).click()
  await frage.getByRole('button', { name: 'Auswahl übernehmen' }).click()
  await expect(frage.getByRole('heading')).toHaveText('Wo hat Max gearbeitet?')
  // every further Merkmal one at a time: the first answer, or "none of these" where several apply
  for (let i = 0; i < 30 && (await frage.count()); i++) {
    await expect(frage).toHaveCount(1)
    const h = await frage.getByRole('heading').innerText()
    const keins = frage.locator('.actions .btn:not(.primary)')
    await ((await keins.count()) ? keins : frage.locator('button.card-btn').first()).click()
    await expect(async () => expect((await frage.count()) === 0 || (await frage.getByRole('heading').innerText()) !== h).toBe(true)).toPass()
    await keinQuerscrollen(page)
  }
  await expect(page.getByText('Alle Merkmale sind beantwortet.')).toBeVisible()
  await keinQuerscrollen(page)
  await gleich()
  // the Startseite counts the same steps, ticked alike
  const stand = await page.getByRole('progressbar').getAttribute('aria-label')
  await page.goto('/#/startseite')
  await expect(page.getByRole('progressbar')).toHaveAttribute('aria-label', stand!)
  await expect(page.locator('ul.fehlt a[href^="#/privat/est/"]')).toHaveCount(Number(await page.getByRole('progressbar').getAttribute('aria-valuemax')) - Number(await page.getByRole('progressbar').getAttribute('aria-valuenow')))
})

test('Privat-Startseite: Chat, Belege, Erklärung; das Panel schätzt aus derselben Abfrage wie das Ergebnis @desktop', async ({ page }) => {
  // a stand-in for an installation's conversation (the open build ships none)
  const modul = `export default { seiten: [{ pfad: 'startseite/c', ort: 'startseite', titel: { de: 'Chat', en: 'Chat' } }], zeigen(el, k) { el.innerHTML = '<p data-testid="ext">' + k.pfad + '</p>' } }`
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: modul }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), erweiterung: '/test-erweiterung.js' } })
  })
  const { h, max } = await haushalt(page)
  await expect(page.locator('nav.side ul a')).toHaveText(['Chat', 'Belege', 'Erklärung'])
  await expect(page.getByTestId('ext')).toHaveText('/startseite')
  // no income yet: the instance's sentence, never "0,00 €"
  await expect(page.getByTestId('zurueck')).toContainText('Voraussichtlich keine Nachzahlung und keine Erstattung.')
  await expect(page.getByTestId('panel-schaetzung')).toHaveCount(0)
  // the slot's event: an input changed elsewhere shows once the extension dispatches `decuma-tax-return`
  const lstb = await api(page.request, 'commands', 'input.set', { year: 2025, kind: 'lohnsteuerbescheinigung', bezug: max, werte: { bruttoarbeitslohn: '60000.00', lohnsteuer: '10000.00' } }, h)
  expect(lstb.status).toBe(200)
  await page.evaluate(() => window.dispatchEvent(new Event('decuma-tax-return')))
  const schaetzung = '1.762,00 €' // the instance's estimate (tax_return.get einfach.amount)
  await expect(page.getByTestId('panel-schaetzung')).toHaveText(schaetzung)
  expect((await api(page.request, 'commands', 'input.set', { year: 2025, id: lstb.body.id, kind: 'lohnsteuerbescheinigung', bezug: max, werte: { bruttoarbeitslohn: '60000.00', lohnsteuer: '12000.00' } }, h)).status).toBe(200)
  await expect(page.getByTestId('panel-schaetzung')).toHaveText(schaetzung)
  await page.evaluate(() => window.dispatchEvent(new Event('decuma-tax-return')))
  const neu = '3.762,00 €' // 2.000 € more Lohnsteuer, 2.000 € more back
  await expect(page.getByTestId('panel-schaetzung')).toHaveText(neu)
  await a11y(page)
  await page.getByRole('link', { name: 'Erklärung', exact: true }).click()
  await expect(page.getByTestId('satz')).toContainText(neu)
})

test('Konto > Haushalt, Anlagen ohne Einträge, englisch', async ({ page }) => {
  await haushalt(page)
  await page.goto('/#/konto/unternehmen/haushalt')
  await expect(page.getByTestId('hh-personen')).toContainText('Erika Mustermann')
  await expect(page.getByTestId('hh-kinder')).toContainText('Kind Mustermann')
  await a11y(page)
  await page.goto('/#/privat/est/anlagen')
  await expect(page.getByRole('link', { name: 'Erfassen Anlage R: Renten' })).toHaveAttribute('href', '#/privat/est/anlagen/r')
  await a11y(page)
  // English
  await api(page.request, 'commands', 'account.set_data', { language: 'en', display_name: 'Max' })
  await page.goto('/#/privat/est/ergebnis')
  await page.reload()
  await expect(page.getByRole('button', { name: 'In detail' })).toBeVisible()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Einkommensteuererklärung 2025')
  await page.goto('/#/privat/est/arbeit')
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('What do your Lohnsteuerbescheinigungen say?')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Belege: eine gelesene Lohnsteuerbescheinigung zeigt ihre Werte und schreibt erst mit „Übernehmen“', async ({ page }) => {
  const { h, max } = await haushalt(page)
  expect((await api(page.request, 'commands', 'input.set', { year: 2025, kind: 'lohnsteuerbescheinigung', bezug: max, werte: { bruttoarbeitslohn: '60000.00', lohnsteuer: '10000.00' } }, h)).status).toBe(200)
  const datei = Buffer.from(`%PDF-1.4\n% Lohnsteuerbescheinigung ${Math.random()}\n%%EOF\n`)
  await lesung(page.request, datei, { lohnsteuerbescheinigung: { '3': { wert: '60500.00', zustand: 'gelesen' }, '4': { wert: '10000.00', zustand: 'bitte_pruefen' } } })
  await page.goto('/#/belege')
  const gruppe = page.locator('[data-art="lohnsteuerbescheinigung"]')
  await gruppe.locator('input[type=file]').first().setInputFiles({ name: 'lsb.pdf', mimeType: 'application/pdf', buffer: datei })
  await expect(gruppe).toContainText('gelesen, bitte prüfen')
  await gruppe.getByRole('link', { name: 'Ansehen' }).click()
  const d = page.getByRole('dialog')
  await expect(d.getByTestId('gelesen')).toContainText('60.500,00 €')
  await expect(d.getByTestId('gelesen')).toContainText('bitte prüfen')
  await a11y(page)
  await keinQuerscrollen(page)
  await d.getByRole('button', { name: 'Übernehmen' }).click()
  await expect(d).toContainText('gelesen und übernommen')
})

/** Fills a text field of the open entry form by its label. */
const fuelle = (page: Page, label: string | RegExp, wert: string) => page.getByTestId('anlage-formular').getByLabel(label, { exact: typeof label === 'string' }).fill(wert)

test('Anlage V: ein Mietobjekt mit seinem Jahr ergibt den Überschuss des Rechenbeispiels', async ({ page }) => {
  await haushalt(page)
  await page.goto('/#/privat/est/anlagen')
  await page.getByRole('link', { name: 'Erfassen Anlage V: Vermietung' }).click()
  await page.getByRole('button', { name: 'Mietobjekt hinzufügen' }).click()
  // the worked example of kb einkommensteuer/anlage-v-vermietung.md, "Anwendung": Überschuss 1.700 €
  for (const [l, w] of [['Bezeichnung', 'Wohnung Musterweg'], ['Jahr der Fertigstellung des Gebäudes', '1995'], ['Übergang von Besitz, Nutzen und Lasten', '2021-07-01'], ['Anschaffungskosten mit Nebenkosten', '225000'], ['Davon Gebäudeanteil', '180000'], ['Miete ohne Umlagen', '9000'], ['Umlagen (Nebenkostenvorauszahlungen)', '1800'], ['Nachzahlung aus der Nebenkostenabrechnung', '120'], ['Schuldzinsen', '2400'], ['Umgelegte Kosten', '1800'], ['Nicht umgelegte Kosten', '360'], ['Fahrten zum Objekt', '4'], ['Einfache Entfernung in km', '25']] as const) await fuelle(page, l, w)
  await fuelle(page, /Anteil von \S+ in Prozent/, '0')
  await page.getByRole('button', { name: 'Reparatur hinzufügen' }).click()
  await fuelle(page, 'Leistungsdatum', '2025-03-15')
  await fuelle(page, 'Betrag ohne Umsatzsteuer', '1000')
  await fuelle(page, 'Bezahlt im Jahr', '2026')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Speichern' }).click()
  // refused by the instance, naming the field; the object is kept and the retry updates it
  await expect(page.getByTestId('anlage-formular').getByRole('alert')).toContainText('Nach 2025 bezahlt')
  await fuelle(page, 'Bezahlt im Jahr', '2025')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByTestId('anlage-formular')).toHaveCount(0)
  await expect(page.locator('.hero')).toHaveText('1.700,00 €')
  await expect(page.getByTestId('anlage-eingabe').locator('li')).toHaveCount(1)
  await expect(page.getByTestId('anlage-eingabe')).toContainText('Miete 9.000,00 €')
})

test('Anlage R: eine gesetzliche Rente mit Beginn 2023 wird mit dem festen steuerfreien Teil besteuert', async ({ page }) => {
  await haushalt(page)
  await page.goto('/#/privat/est/anlagen/r')
  await page.getByRole('button', { name: 'Rente hinzufügen' }).click()
  // kb einkommensteuer/anlage-r-renten.md, "Anwendung": 24.000 minus 4.025 steuerfrei = 19.975, minus 102 Pauschbetrag
  await page.getByLabel('Wer bezieht die Rente?').selectOption({ label: 'Erika Mustermann' })
  for (const [l, w] of [['Beginn der Rente', '2023-03-01'], ['Rente 2025, brutto', '24000'], ['Davon Rentenanpassungsbetrag', '25000'], ['Rente im Jahr nach dem Beginn', '23000']] as const) await fuelle(page, l, w)
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByTestId('anlage-formular').getByRole('alert')).toContainText('Teil des Jahresbetrags')
  await expect(page.getByLabel('Davon Rentenanpassungsbetrag')).toHaveAttribute('aria-invalid', 'true')
  await fuelle(page, 'Davon Rentenanpassungsbetrag', '1000')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByTestId('anlage-formular')).toHaveCount(0)
  await expect(page.locator('.hero')).toHaveText('19.873,00 €')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Anlage G: Gewinn und Hebesatz eines Betriebs ohne Bücher; ein Hebesatz unter dem Mindesthebesatz wird abgelehnt', async ({ page }) => {
  const { h, max } = await haushalt(page)
  expect((await api(page.request, 'commands', 'betrieb.create', { name: 'Muster Handel', person_id: max, taetigkeitsart: 'gewerbebetrieb' }, h)).status).toBe(200)
  await page.goto('/#/privat/est/anlagen/g')
  await page.reload()
  await page.getByRole('button', { name: 'Gewinn erfassen Muster Handel' }).click()
  await expect(page.getByRole('radio', { name: 'Anlage G: Gewerbebetrieb' })).toBeChecked()
  await fuelle(page, 'Gewinn 2025', '30000')
  await fuelle(page, 'Hebesatz der Gemeinde in Prozent', '100')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByTestId('anlage-formular').getByRole('alert')).toContainText('Mindesthebesatz')
  await expect(page.getByLabel('Hebesatz der Gemeinde in Prozent')).toHaveAttribute('aria-invalid', 'true')
  await fuelle(page, 'Hebesatz der Gemeinde in Prozent', '400')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.locator('.hero')).toHaveText('30.000,00 €')
  // the Gewerbesteuer follows once the Rückfrage on Hinzurechnungen is answered
  await page.locator('[data-frage="gewerbesteuer_hinzurechnungen"]').getByRole('radio', { name: 'Nein' }).check()
  await expect(page.getByTestId('gewerbesteuer')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
})
