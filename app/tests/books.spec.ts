// Books 1 in the browser: scanning view, result cards, capture form, Vorgang sheet with
// correction, Belege without Buchung, Journal and Kontenplan, a Mandant "Privat". One test per
// acceptance criterion with a screen; every one runs at 390 px and at 1280 px.
import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import { test, expect, a11y, api, konto, anmelden, keinQuerscrollen, png, pdf, einliefern, lesung, kasse } from './hilfe'

type Kat = { schluessel: string; satz: string; direction: string; konto: string; steuerschluessel: Record<string, string> }
const heute = () => new Date().toLocaleDateString('sv-SE')

/** Two Kategorien of expenses with different rates (19 and 7 percent), from the rule data. */
async function zweiSaetze(page: Page): Promise<[Kat, string, Kat, string]> {
  const k: Kat[] = (await api(page.request, 'queries', 'category.list', { date: heute(), direction: 'ausgabe' })).body.eintraege
  const mit = (p: string) => {
    for (const x of k) for (const s of Object.keys(x.steuerschluessel)) if (Number(s) === Number(p)) return [x, s] as const
    throw new Error(`no Kategorie with ${p} %`)
  }
  const [a, sa] = mit('19')
  const [b, sb] = mit('7')
  return [a, sa, b, sb]
}

async function scannen(page: Page, isMobile: boolean, seiten: Buffer[]) {
  await page.goto('/#/startseite/scannen')
  const dateien = seiten.map((b, i) => ({ name: `seite-${i + 1}.png`, mimeType: 'image/png', buffer: b }))
  if (isMobile) {
    // The camera is the system camera through a file input with capture; the test hands it the photos.
    for (const d of dateien) await page.getByTestId('kamera').setInputFiles(d)
  } else await page.getByTestId('datei').setInputFiles(dateien)
  await expect(page.getByRole('heading', { name: `Beleg 1 · ${seiten.length} Seiten` })).toBeVisible()
  await a11y(page)
  await page.getByRole('button', { name: isMobile ? 'Fertig' : 'Fertig: 1 einreichen' }).click()
}

const journal = async (page: Page, mandant: string) => (await api(page.request, 'queries', 'journal.list', { per_page: 500 }, { 'Decuma-Mandant': mandant })).body

test('Scannen: zwei Fotos ein Beleg, Fertig, Erfassen mit zwei Steuersätzen, Passt, Rückgängig lässt Buchung und Storno', async ({ page, isMobile }) => {
  const { mandant } = await konto(page, { mandant: 'Scan Muster GmbH' })
  const [a, sa, b, sb] = await zweiSaetze(page)
  await scannen(page, isMobile, [png(), png()])
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('erhalten')
  await expect(karte).toContainText('Der Beleg liegt im Eingang')
  await a11y(page)
  await karte.getByRole('link', { name: 'Erfassen' }).click()

  const form = page.getByRole('dialog', { name: 'Beleg erfassen' })
  await form.getByLabel('Aussteller').fill('Bürobedarf Muster')
  // an unread Beleg leaves the Belegdatum empty (no guess)
  await expect(form.getByLabel('Belegdatum')).toHaveValue('')
  await form.getByLabel('Belegdatum').fill(heute())
  await form.getByLabel('Leistungsdatum').fill(heute())
  await form.getByLabel('Kategorie').first().selectOption({ label: a.satz })
  if (Object.keys(a.steuerschluessel).length > 1) await form.getByLabel(/^Steuersatz/).first().selectOption(sa)
  await expect(form.getByLabel(/^Steuersatz/).first()).toHaveValue(sa)
  await form.getByLabel('Netto').first().fill('100,00')
  await expect(form.getByLabel('Betrag brutto').first()).toHaveValue('119,00')
  await form.getByRole('button', { name: 'Weiteren Steuersatz hinzufügen' }).click()
  await form.getByLabel('Kategorie').nth(1).selectOption({ label: b.satz })
  if (Object.keys(b.steuerschluessel).length > 1) await form.getByLabel(/^Steuersatz/).nth(1).selectOption(sb)
  await expect(form.getByLabel(/^Steuersatz/).nth(1)).toHaveValue(sb)
  await form.getByLabel('Netto').nth(1).fill('50,00')
  await expect(form.getByLabel('Betrag brutto').nth(1)).toHaveValue('53,50')
  await expect(form.getByLabel('Wie bezahlt?')).toHaveValue('noch_offen')
  await a11y(page)
  await keinQuerscrollen(page)
  await form.getByRole('button', { name: 'Passt, buchen' }).click()

  // Back on the result cards; the toast offers "Rückgängig" for 10 seconds.
  await expect(page).toHaveURL(/#\/startseite\/scannen$/)
  const toast = page.locator('.toast')
  await expect(toast).toContainText('Gebucht.')
  const gebucht = await journal(page, mandant!)
  expect(gebucht.rows).toHaveLength(1)
  const buchung = gebucht.rows[0]
  expect(buchung.soll).toBe(buchung.haben)
  expect(buchung.rows.filter((z: { steuerschluessel: string | null; role: string }) => z.role === 'basis').map((z: { steuerschluessel: string }) => z.steuerschluessel).sort()).toEqual([a.steuerschluessel[sa], b.steuerschluessel[sb]].sort())
  await toast.getByRole('button', { name: 'Rückgängig' }).click()
  await expect(toast).toContainText('Der Vorgang ist wieder offen')

  const nachher = await journal(page, mandant!)
  expect(nachher.rows).toHaveLength(2)
  const storno = nachher.rows.find((x: { kind: string }) => x.kind === 'storno')
  expect(storno.storno_von).toBe(buchung.buchung_id)
  const v = (await api(page.request, 'queries', 'case.get', { case_id: buchung.case_id }, { 'Decuma-Mandant': mandant! })).body
  expect(v.state).not.toBe('gebucht')
  const beleg = (await api(page.request, 'queries', 'beleg.get', { beleg_id: buchung.belege[0].beleg_id }, { 'Decuma-Mandant': mandant! })).body
  expect(beleg.pages).toHaveLength(2)

  // The Journal shows both, the Storno linked to its original.
  await page.goto('/#/auswertungen/journal')
  await expect(page.getByRole('table', { name: 'Journal' }).locator('tbody tr')).toHaveCount(2)
  await a11y(page)
})

test('Vorsteuer mit Rechnung aus dem Vormonat: die Ablehnung fragt "Rechnung erhalten am", mit dem Tag wird gebucht', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Eingang Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const e = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  const d = new Date()
  const vormonat = new Date(d.getFullYear(), d.getMonth() - 1, 15).toLocaleDateString('sv-SE')
  await page.goto(`/#/eingang/neu?beleg=${e.beleg_id}&vorgang=${e.case_id}`)
  const form = page.getByRole('dialog', { name: 'Beleg erfassen' })
  await form.getByLabel('Belegdatum').fill(vormonat)
  await form.getByLabel('Leistungsdatum').fill(vormonat)
  await form.getByLabel('Kategorie').selectOption({ label: a.satz })
  if (Object.keys(a.steuerschluessel).length > 1) await form.getByLabel(/^Steuersatz/).selectOption(sa)
  await form.getByLabel('Netto').fill('100,00')
  await expect(form.getByLabel('Rechnung erhalten am')).toHaveCount(0)
  await form.getByRole('button', { name: 'Passt, buchen' }).click()
  // The refusal as the instance sent it, and the field it names.
  await expect(form.locator('.refusal[data-code="validation"]')).toContainText('Rechnung erhalten am')
  await form.getByLabel('Rechnung erhalten am').fill(heute())
  await a11y(page)
  await form.getByRole('button', { name: 'Passt, buchen' }).click()
  await expect(page.locator('.toast')).toContainText('Gebucht.')
  const b = (await journal(page, mandant!)).rows[0]
  const vst = b.rows.find((z: { role: string }) => z.role === 'vorsteuer')
  expect(vst.meldedatum).toBe(heute())
})

test('Lesung mit "bitte prüfen": Karte und Vorgang zeigen das Feld, "Passt, buchen" erst nach "Stimmt", ein abweichender Betrag warnt vorher', async ({ page, isMobile }) => {
  const { mandant } = await konto(page, { mandant: 'Lese Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const bild = png()
  await lesung(page.request, bild, {
    aussteller: { wert: 'Hosting Muster GmbH', zustand: 'gelesen' },
    belegdatum: { wert: heute(), zustand: 'bitte_pruefen' },
    leistungsdatum: { wert: heute(), zustand: 'gelesen' },
    brutto: { wert: '59.50', zustand: 'gelesen' },
    zeilen: [{ kategorie: { wert: a.schluessel, zustand: 'gelesen' }, steuersatz: { wert: sa, zustand: 'gelesen' }, brutto: { wert: '59.50', zustand: 'gelesen' } }],
  })
  await scannen(page, isMobile, [bild])
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('Hosting Muster GmbH')
  await expect(karte).toContainText('bitte prüfen')
  await expect(karte.getByRole('button', { name: 'Passt, buchen' })).toHaveCount(0)
  await a11y(page)

  // The sheet of the same Vorgang marks the field too, and closes back to the cards.
  await karte.getByRole('link', { name: 'Ansehen' }).click()
  const sheet = page.getByRole('dialog')
  await expect(sheet.locator('.feldzeile', { hasText: 'Belegdatum' })).toContainText('bitte prüfen')
  await expect(sheet.getByRole('button', { name: 'Passt, buchen' })).toBeDisabled()
  await a11y(page)
  await sheet.getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(/#\/startseite\/scannen$/)

  // A typed gross amount that differs from the reading shows the warning beside its field.
  await karte.getByLabel(/Betrag brutto/).fill('53,55')
  await expect(karte.locator('[data-code="amount_differs_from_beleg"]')).toContainText('59,50 €')
  await karte.getByLabel(/Betrag brutto/).fill('59,50')
  await expect(karte.locator('[data-code="amount_differs_from_beleg"]')).toHaveCount(0)

  await karte.getByRole('button', { name: /^Stimmt/ }).click()
  await expect(karte).toContainText('von dir')
  await karte.getByRole('button', { name: 'Passt, buchen' }).click()
  await expect(page.locator('.toast')).toContainText('Gebucht.')
  await expect(karte).toContainText('gebucht')
  expect((await journal(page, mandant!)).rows).toHaveLength(1)
})

test('Korrektur eines gelesenen Betrags auf einem gebuchten Vorgang: neue Belegdaten, Storno und neue Buchung, die Lesung bleibt lesbar', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Korrektur Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const bild = png()
  await lesung(page.request, bild, {
    aussteller: { wert: 'Druckerei Muster', zustand: 'gelesen' },
    belegdatum: { wert: heute(), zustand: 'gelesen' },
    leistungsdatum: { wert: heute(), zustand: 'gelesen' },
    brutto: { wert: '119.00', zustand: 'gelesen' },
    zeilen: [{ kategorie: { wert: a.schluessel, zustand: 'gelesen' }, steuersatz: { wert: sa, zustand: 'gelesen' }, netto: { wert: '100.00', zustand: 'gelesen' }, steuer: { wert: '19.00', zustand: 'gelesen' }, brutto: { wert: '119.00', zustand: 'gelesen' } }],
  })
  const e = await einliefern(page.request, mandant!, [bild])
  const h = { 'Decuma-Mandant': mandant! }
  const erst = await api(page.request, 'commands', 'buchung.record', { beleg_id: e.beleg_id, case_id: e.case_id, belegdaten: { aussteller: 'Druckerei Muster', belegdatum: heute(), leistungsdatum: heute(), rows: [{ category: a.schluessel, steuersatz: sa, netto: '100.00' }] }, paid: 'bank' }, h)
  expect(erst.status, JSON.stringify(erst.body)).toBe(200)

  await page.goto(`/#/belege/alle/${e.beleg_id}`)
  const sheet = page.getByRole('dialog', { name: 'Druckerei Muster' })
  await expect(sheet).toContainText('Gebucht von dir')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Korrigieren' }).click()
  await sheet.getByLabel('Netto').first().fill('110,00')
  await expect(sheet.getByLabel('Betrag brutto').first()).toHaveValue('130,90')
  await sheet.getByRole('button', { name: 'Korrektur speichern' }).click()
  const frage = page.getByRole('dialog', { name: 'Korrektur buchen?' })
  await expect(frage).toContainText('storniert die Buchung')
  await a11y(page)
  await frage.getByRole('button', { name: 'Korrektur buchen' }).click()
  await expect(sheet).toContainText('korrigiert von dir')
  await expect(sheet).toContainText('vorher: 100,00 € (Netto)')

  const beleg = (await api(page.request, 'queries', 'beleg.get', { beleg_id: e.beleg_id }, h)).body
  expect(beleg.history.length).toBeGreaterThanOrEqual(3)
  expect(beleg.history.some((x: { quelle: string }) => x.quelle === 'port')).toBe(true)
  const j = await journal(page, mandant!)
  expect(j.rows.map((x: { kind: string }) => x.kind).sort()).toEqual(['buchung', 'buchung', 'storno'])
  await a11y(page)
})

// UI check train 8 #5: the currency read from a Beleg stays with it; a USD amount is never booked as euros.
test('Beleg in fremder Währung: Beträge in USD, die Währung geht mit der Buchung', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Dollar Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const bild = png()
  await lesung(page.request, bild, {
    aussteller: { wert: 'Cloud Muster Inc.', zustand: 'gelesen' },
    belegdatum: { wert: heute(), zustand: 'gelesen' },
    leistungsdatum: { wert: heute(), zustand: 'gelesen' },
    waehrung: { wert: 'USD', zustand: 'gelesen' },
    zeilen: [{ kategorie: { wert: a.schluessel, zustand: 'gelesen' }, steuersatz: { wert: sa, zustand: 'gelesen' }, brutto: { wert: '100.00', zustand: 'gelesen' } }],
  })
  const e = await einliefern(page.request, mandant!, [bild])
  await page.goto(`/#/eingang/${e.case_id}`)
  const sheet = page.getByRole('dialog', { name: 'Cloud Muster Inc.' })
  await expect(sheet.getByTestId('fremdwaehrung')).toContainText('USD')
  await expect(sheet.locator('.summen')).toContainText('100,00 USD')
  const gesendet = page.waitForRequest((r) => r.url().endsWith('/v1/commands/buchung.record'))
  await sheet.getByRole('button', { name: 'Passt, buchen' }).click()
  expect((await gesendet).postDataJSON().payload.belegdaten.waehrung).toBe('USD')
  await keinQuerscrollen(page)
})

test('Belege ohne Buchung: Buchen, Zu einer Buchung hinzufügen, Nicht relevant nur mit Grund', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Offen Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const h = { 'Decuma-Mandant': mandant! }
  await kasse(page.request, h)
  const gebucht = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  const b = await api(page.request, 'commands', 'buchung.record', { beleg_id: gebucht.beleg_id, belegdaten: { aussteller: 'Telefon Muster', belegdatum: heute(), leistungsdatum: heute(), rows: [{ category: a.schluessel, steuersatz: sa, netto: '40.00' }] }, paid: 'bank' }, h)
  expect(b.status, JSON.stringify(b.body)).toBe(200)
  const zumBuchen = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  const zumZuordnen = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  const zumSchliessen = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')

  await page.goto('/#/belege/ohne-buchung')
  const tabelle = page.getByRole('table', { name: 'Ohne Buchung' })
  await expect(tabelle.locator('tbody tr')).toHaveCount(3)
  await expect(page.getByText('Jeder wartet auf einen Schritt von dir')).toBeVisible()
  await expect(tabelle).toContainText('noch nicht erfasst')
  await a11y(page)
  await keinQuerscrollen(page)

  // Nicht relevant: refused without a reason, closed with one.
  const zeile = (id: string) => tabelle.locator('tbody tr').filter({ has: page.locator(`a[href*="${id}"]`) })
  await zeile(zumSchliessen.beleg_id).getByRole('button', { name: /^Nicht relevant/ }).click()
  const dialog = page.getByRole('dialog', { name: /als nicht relevant schließen\?$/ })
  await a11y(page)
  await dialog.getByRole('button', { name: 'Erledigen' }).click()
  await expect(dialog.locator('.refusal[data-code="validation"]')).toBeVisible()
  await dialog.getByLabel('Grund').selectOption('kein_beleg')
  await dialog.getByRole('button', { name: 'Erledigen' }).click()
  await expect(tabelle.locator('tbody tr')).toHaveCount(2)

  // Zu einer Buchung hinzufügen: the Beleg becomes evidence of the existing Buchung.
  await zeile(zumZuordnen.beleg_id).getByRole('button', { name: /^Zu einer Buchung hinzufügen/ }).click()
  const zu = page.getByRole('dialog', { name: /zu einer Buchung hinzufügen\?$/ })
  await zu.getByRole('radio', { name: /Telefon Muster/ }).check()
  await a11y(page)
  await zu.getByRole('button', { name: 'Zu einer Buchung hinzufügen' }).click()
  await expect(tabelle.locator('tbody tr')).toHaveCount(1)
  const buchung = (await api(page.request, 'queries', 'buchung.get', { buchung_id: b.body.buchung_id }, h)).body
  expect(buchung.belege.map((x: { beleg_id: string }) => x.beleg_id)).toContain(zumZuordnen.beleg_id)
  expect((await journal(page, mandant!)).rows).toHaveLength(1)

  // Buchen: the capture form beside the document, then back to the tab with its filters.
  await zeile(zumBuchen.beleg_id).getByRole('link', { name: /^Erfassen/ }).click()
  const sheet = page.getByRole('dialog')
  await sheet.getByRole('link', { name: 'Erfassen' }).click()
  const form = page.getByRole('dialog', { name: 'Beleg erfassen' })
  await form.getByLabel('Belegdatum').fill(heute())
  await form.getByLabel('Leistungsdatum').fill(heute())
  await form.getByLabel('Kategorie').first().selectOption({ label: a.satz })
  await form.getByLabel('Betrag brutto').first().fill('11,90')
  await form.getByLabel('Wie bezahlt?').selectOption('bar')
  await form.getByRole('button', { name: 'Passt, buchen' }).click()
  await expect(page.locator('.toast')).toContainText('Gebucht.')
  await page.goto('/#/belege/ohne-buchung')
  await expect(page.getByRole('table', { name: 'Ohne Buchung' }).locator('tbody tr')).toHaveCount(0)
  expect((await journal(page, mandant!)).rows).toHaveLength(2)
})

test('Journal und Kontenplan: vom Saldo zum Kontoblatt, zur Buchung, zum Beleg und zurück mit Filter; Fußsummen gleich der gerechneten Summe', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Journal Muster GmbH' })
  const [a, sa, b, sb] = await zweiSaetze(page)
  const h = { 'Decuma-Mandant': mandant! }
  // Three captures with round amounts; each Buchung is its gross amount on both sides.
  const netto = [[a, sa, 100], [b, sb, 200], [a, sa, 300]] as const
  let erwartet = 0
  for (const [k, satz, n] of netto) {
    const e = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
    const r = await api(page.request, 'commands', 'buchung.record', { beleg_id: e.beleg_id, belegdaten: { aussteller: 'Muster Lieferant', belegdatum: heute(), leistungsdatum: heute(), rows: [{ category: k.schluessel, steuersatz: satz, netto: `${n}.00` }] }, paid: 'bank' }, h)
    expect(r.status, JSON.stringify(r.body)).toBe(200)
    erwartet += n * 100 + Math.round(n * Number(satz))
  }
  const euro = (c: number) => `${(c / 100).toLocaleString('de-DE', { minimumFractionDigits: 2 })} €`

  await page.goto('/#/auswertungen/journal')
  await expect(page.getByTestId('summe-soll')).toHaveText(euro(erwartet))
  await expect(page.getByTestId('summe-haben')).toHaveText(euro(erwartet))
  await expect(page.getByTestId('summe-saldo')).toHaveText(euro(0))
  await a11y(page)
  await keinQuerscrollen(page)

  await page.goto('/#/auswertungen/kontenplan')
  const plan = page.getByRole('table', { name: 'Kontenplan' })
  await expect(plan.locator('tbody tr.gruppe').first()).toBeVisible()
  await a11y(page)
  // The Konto of the first Kategorie: its sheet, a line, the Buchung, its Beleg, and back.
  await plan.locator('tbody tr', { hasText: a.konto }).getByRole('link').click()
  const blatt = page.getByRole('dialog')
  await expect(blatt.getByTestId('endsaldo')).toHaveText(euro(40000))
  await a11y(page)
  const kontoUrl = page.url()
  await blatt.locator('tbody a').first().click()
  await expect(page).toHaveURL(/#\/auswertungen\/journal\/[0-9a-f-]+\?von=/)
  const buchung = page.getByRole('dialog')
  await expect(buchung.getByRole('table', { name: 'Buchungszeilen' })).toBeVisible()
  await a11y(page)
  const buchungUrl = page.url()
  await buchung.getByRole('link', { name: /^Beleg / }).first().click()
  await expect(page).toHaveURL(/#\/belege\/alle\/[0-9a-f-]+\?von=/)
  await a11y(page)
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(buchungUrl)
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(kontoUrl)

  // A filtered Journal keeps its filter through a Buchung and back.
  await page.goto('/#/auswertungen/journal?zeit=jahr&q=Muster')
  await page.getByRole('table', { name: 'Journal' }).locator('tbody tr').first().locator('a').first().click()
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(/#\/auswertungen\/journal\?zeit=jahr&q=Muster$/)
})

test('Privat: Beleg hochladen, unter Belege sehen, Original herunterladen; kein Journal und not_allowed', async ({ page, isMobile }) => {
  await konto(page)
  const m = await api(page.request, 'commands', 'mandant.create', { display_name: 'Erika Muster', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Erika', last_name: 'Muster' }] })
  const h = { 'Decuma-Mandant': m.body.mandant_id }
  const bild = png()
  await page.goto('/#/startseite/scannen')
  if (isMobile) await page.getByTestId('kamera').setInputFiles({ name: 'quittung.png', mimeType: 'image/png', buffer: bild })
  else await page.getByTestId('datei').setInputFiles({ name: 'quittung.png', mimeType: 'image/png', buffer: bild })
  await page.getByRole('button', { name: isMobile ? 'Fertig' : 'Fertig: 1 einreichen' }).click()
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('Der Beleg liegt unter Belege')
  await a11y(page)

  // No Eingang, no Auswertungen, no Profi-Ansicht for a Mandant without a Betrieb.
  if (isMobile) await expect(page.locator('.mbar')).not.toContainText('Eingang')
  else {
    await expect(page.locator('nav.side')).not.toContainText('Eingang')
    await expect(page.locator('nav.side')).not.toContainText('Auswertungen')
    await expect(page.getByLabel('Profi-Ansicht')).toHaveCount(0)
  }
  await page.goto('/#/belege/alle')
  const tabelle = page.getByRole('table', { name: 'Belege' })
  await expect(tabelle.locator('tbody tr')).toHaveCount(1)
  await a11y(page)
  await tabelle.locator('tbody a').first().click()
  const sheet = page.getByRole('dialog')
  await expect(sheet.getByRole('button', { name: 'Korrigieren' })).toHaveCount(0)
  await expect(sheet.getByRole('button', { name: 'Passt, buchen' })).toHaveCount(0)
  await a11y(page)
  const [download] = await Promise.all([page.waitForEvent('download'), sheet.getByRole('button', { name: 'Original herunterladen' }).click()])
  expect(readFileSync((await download.path())!).equals(bild)).toBe(true)

  const nein = await api(page.request, 'commands', 'buchung.post', { date: heute(), text: 'x', rows: [], eigenbeleg: { rationale: 'x', empfaenger: 'x', zweck: 'x' } }, h)
  expect(nein.status).toBe(403)
  expect(nein.body.code).toBe('not_allowed')
})

test('Dubletten: ablehnen verlinkt den vorhandenen Beleg, zulassen legt ihn markiert an; beides mit Warnung', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Doppel Muster GmbH' })
  const bild = png()
  const senden = async () => {
    await page.goto('/#/startseite/scannen')
    await page.getByTestId(isMobile ? 'kamera' : 'datei').setInputFiles({ name: 'rechnung.png', mimeType: 'image/png', buffer: bild })
    await page.getByRole('button', { name: isMobile ? 'Fertig' : 'Fertig: 1 einreichen' }).click()
    await expect(page.getByRole('article').first()).toContainText('erhalten')
  }
  await senden()
  await senden()
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('Diesen Beleg gibt es schon')
  await expect(karte.locator('[data-code="dublette"]')).toBeVisible()
  await expect(karte.getByRole('link', { name: 'Vorhandenen Beleg ansehen' })).toBeVisible()
  await a11y(page)

  await page.goto('/#/eingang/einstellungen')
  await page.getByRole('radio', { name: /Zulassen/ }).check()
  await expect(page.locator('.toast')).toContainText('Gespeichert.')
  await a11y(page)
  await senden()
  const zweite = page.getByRole('article').first()
  await expect(zweite.locator('[data-code="dublette"]')).toBeVisible()
  await expect(zweite).not.toContainText('Diesen Beleg gibt es schon')
  await page.goto('/#/belege/alle')
  await expect(page.getByRole('table', { name: 'Belege' }).locator('tbody tr')).toHaveCount(2)
})

test('Abgelehnte Datei: ein nicht angenommener Typ steht mit detail auf seiner Karte, nichts sonst', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Typ Muster GmbH' })
  await page.goto('/#/startseite/scannen')
  await page.getByTestId('datei').setInputFiles({ name: 'notiz.txt', mimeType: 'text/plain', buffer: Buffer.from('keine Rechnung') })
  await page.getByRole('button', { name: isMobile ? 'Fertig' : 'Fertig: 1 einreichen' }).click()
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('nicht angenommen')
  await expect(karte.locator('.refusal[data-code="validation"]')).toContainText('application/pdf')
  await a11y(page)
  await page.goto('/#/belege/alle')
  await expect(page.getByRole('table', { name: 'Belege' }).locator('tbody tr')).toHaveCount(0)
})

test('Onboarding endet mit dem ersten Beleg: der Schritt öffnet die Scan-Ansicht', async ({ page }) => {
  await konto(page)
  await page.goto('/#/start')
  await page.getByRole('button', { name: 'Für mein Unternehmen' }).click()
  await page.getByRole('button', { name: /^Unternehmen/ }).click()
  await page.getByRole('button', { name: 'GmbH', exact: true }).click()
  await page.getByLabel('Vorname').fill('Erika')
  await page.getByLabel('Nachname').fill('Muster')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByLabel('Name des Unternehmens').fill('Erster Beleg Muster GmbH')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByRole('button', { name: 'Ja', exact: true }).click()
  await page.getByRole('button', { name: 'Jedes Quartal' }).click()
  await page.getByRole('button', { name: 'Unternehmen anlegen' }).click()
  await expect(page.getByRole('heading', { name: 'Erster Beleg' })).toBeVisible()
  await a11y(page)
  await page.getByRole('link', { name: 'Ersten Beleg hochladen' }).click()
  await expect(page).toHaveURL(/#\/startseite\/scannen$/)
  await expect(page.getByRole('link', { name: 'Scannen', exact: true })).toHaveAttribute('aria-current', 'page')
  await a11y(page)
})

test('Zu erledigen: "Ist das derselbe Beleg?" mit beiden Dokumenten, Antwort mit einem Tipp, keine Buchung', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Frage Muster GmbH' })
  const [a, sa] = await zweiSaetze(page)
  const felder = {
    aussteller: { wert: 'Werkstatt Muster', zustand: 'gelesen' },
    rechnungsnummer: { wert: 'RE-100', zustand: 'gelesen' },
    belegdatum: { wert: heute(), zustand: 'gelesen' },
    leistungsdatum: { wert: heute(), zustand: 'gelesen' },
    brutto: { wert: '119.00', zustand: 'gelesen' },
    zeilen: [{ kategorie: { wert: a.schluessel, zustand: 'gelesen' }, steuersatz: { wert: sa, zustand: 'gelesen' }, brutto: { wert: '119.00', zustand: 'gelesen' } }],
  }
  const [foto, scan] = [png(), png()]
  await lesung(page.request, foto, felder)
  await lesung(page.request, scan, felder)
  await einliefern(page.request, mandant!, [foto])
  const zweite = await einliefern(page.request, mandant!, [scan])
  expect(zweite.state).toBe('rueckfrage')

  await page.goto('/#/startseite/erledigen')
  const frage = page.locator('.queue > li', { hasText: 'derselbe' })
  await expect(frage.getByRole('button')).not.toHaveCount(0)
  await a11y(page)
  await frage.getByRole('link').first().click()
  const sheet = page.getByRole('dialog')
  await expect(sheet.getByRole('figure', { name: 'Dokument' })).toHaveCount(2)
  await a11y(page)
  await sheet.getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(/#\/startseite\/erledigen$/)
  // The answers arrive in the language of the app, as the instance wrote them.
  await page.locator('.queue > li', { hasText: 'derselbe' }).getByRole('button', { name: 'Ja, derselbe Beleg' }).click()
  await expect(page.locator('.toast')).toContainText('Beantwortet.')
  expect((await journal(page, mandant!)).rows).toHaveLength(0)
})

test('Journal der Muster GmbH: die Fußsummen gleich der Summe, die der Test aus den Buchungen des Seeds rechnet', async ({ page }) => {
  await anmelden(page, 'erika.muster@example.com', 'muster-passwort-2026')
  await expect(page).toHaveURL(/#\/startseite/)
  const mandant = (await api(page.request, 'queries', 'mandant.list')).body.rows.find((m: { display_name: string }) => m.display_name === 'Muster GmbH').mandant_id
  const alle = await journal(page, mandant)
  expect(alle.rows.length).toBeGreaterThan(0)
  const cents = (v: string | number) => Math.round(Number(v) * 100)
  const soll = alle.rows.reduce((s: number, b: { soll: string }) => s + cents(b.soll), 0)
  const haben = alle.rows.reduce((s: number, b: { haben: string }) => s + cents(b.haben), 0)
  const euro = (c: number) => `${(c / 100).toLocaleString('de-DE', { minimumFractionDigits: 2 })} €`
  await page.goto('/#/auswertungen/journal?pro=100')
  await expect(page.getByTestId('summe-soll')).toHaveText(euro(soll))
  await expect(page.getByTestId('summe-haben')).toHaveText(euro(haben))
  await a11y(page)
  await keinQuerscrollen(page)
})
