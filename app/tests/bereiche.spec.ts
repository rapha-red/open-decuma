// UI round 2 in the browser: the Übersicht of Einnahmen and Ausgaben, the Eingangsrechnungen, the
// Eingang with Kategorie and the bulk booking of Vorschläge, the paid column of the Belege, the
// Meldungen by kind, the switch of the closing entries, the Rechnung head and the company card.
// On the seeded Muster GmbH (read only) except the bulk booking, which uses a new Mandant.
import { test, expect, a11y, keinQuerscrollen, api, konto, einliefern, lesung, png } from './hilfe'
import type { Page } from '@playwright/test'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.list')
  return m.body.rows.find((x: { display_name: string }) => x.display_name === 'Muster GmbH').mandant_id as string
}

test('Ausgaben und Einnahmen: die Übersicht zeigt das Jahr bis heute und das Offene, die Eingangsrechnungen nur erhaltene Rechnungen und alles, was noch zu bezahlen ist', async ({ page }) => {
  const mandant = await muster(page)
  await page.goto('/#/ausgaben')
  await expect(page).toHaveURL(/#\/ausgaben\/uebersicht$/)
  await expect(page.getByTestId('bu-summe')).toContainText('€')
  // "Noch zu bezahlen" is the open rest of the Eingangsrechnungen, those booked without Belegdaten included.
  const er = (await api(page.request, 'queries', 'incoming_invoice.list', { per_page: 100 }, { 'Decuma-Mandant': mandant })).body.rows as { remainder: string | null }[]
  const summe = er.reduce((s, z) => s + Math.round(Number(z.remainder ?? 0) * 100), 0) / 100
  await expect(page.getByTestId('bu-offen')).toContainText(summe.toLocaleString('de-DE', { minimumFractionDigits: 2 }) + ' €')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('navigation', { name: 'Ausgaben' }).getByRole('link', { name: 'Eingangsrechnungen' }).click()
  await expect(page.getByTestId('er-zahlung').first()).toBeVisible()
  await expect(page.getByTestId('er-ohne-belegdaten').first()).toBeVisible()
  // The Muster GmbH's own invoices (AR-…) are Einnahmen, never Eingangsrechnungen.
  await expect(page.getByRole('table')).not.toContainText('AR-2026-')
  await page.goto('/#/einnahmen')
  await expect(page.getByTestId('bu-summe')).toContainText('Erträge')
})

test('Meldungen: der Filter Stand bietet jeden Stand, den die Liste zeigt, und filtert genau danach', async ({ page }) => {
  await muster(page)
  await page.goto('/#/steuern/meldungen')
  const stand = page.locator('select').filter({ has: page.locator('option', { hasText: 'Stand: Alle' }) })
  // every row but the Jahresabschluss, whose cell counts its steps
  const zellen = page.locator('tr[data-testid^="zeile-"]:not([data-testid^="zeile-ja-"]) td[data-label="Stand"]')
  const staende = async () => [...new Set((await zellen.allInnerTexts()).map((x) => x.trim()))].sort()
  const angeboten = async () => (await stand.locator('option').allInnerTexts()).slice(1).sort()
  // the Voranmeldungen and the yearly rows arrive by separate queries: wait for both kinds
  await expect.poll(staende).toEqual(expect.arrayContaining(['bereit zur Freigabe', 'wartet auf den Jahresabschluss']))
  const gezeigt = await staende()
  expect(await angeboten()).toEqual(gezeigt)
  for (const s of ['bereit zur Freigabe', 'wartet auf den Jahresabschluss']) {
    await stand.selectOption({ label: s })
    await expect.poll(staende).toEqual([s])
  }
})

test('Lohn > Zahlungen: bezahlt wird vom Geschäftskonto (dem Konto auf dem Bankkonto des Kontenplans), nicht vom Tagesgeld', async ({ page }) => {
  await muster(page)
  await page.goto('/#/lohn/zahlungen')
  await expect(page.getByLabel('Bezahlt vom Bankkonto').locator('option:checked')).toHaveText('Geschäftskonto')
})

test('Vorbereiten: „Wird geladen“ bis die Prüfungen da sind, Steuerschlüssel nur in der Profi-Ansicht, englische Prüftexte mit englischen Beträgen', async ({ page }) => {
  const mandant = await muster(page)
  // the seeded Muster GmbH: its year 2026 carries the Verprobung per Steuerschlüssel
  await page.route('**/v1/queries/closing.workbook', async (r) => {
    await new Promise((ok) => setTimeout(ok, 1500))
    await r.continue()
  })
  await page.goto('/#/steuern/jahresabschluss/2026/vorbereiten')
  await expect(page.getByTestId('ja-laedt')).toBeVisible()
  const pruefungen = page.locator('[data-testid^="pruefung-"]')
  await expect(pruefungen.first()).toBeVisible()
  await expect(page.getByTestId('ja-laedt')).toHaveCount(0)
  await expect(page.locator('main')).not.toContainText(/\b[A-Z]+_[A-Z0-9_]+\b/)
  await expect(page.getByTestId('pruefung-schluessel')).toHaveCount(0)
  // Profi-Ansicht on (remembered per Account in the browser; on the phone its switch sits in the closed menu)
  const konto = (await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' })).body.account_id // synthetic seed password, leakguard: allow
  await page.evaluate((id) => localStorage.setItem(`decuma.profi.${id}`, '1'), konto)
  await page.reload()
  await expect(page.getByTestId('pruefung-schluessel').first()).toHaveText(/^[A-Z]+_[A-Z0-9_]+$/)
  const am = (await api(page.request, 'queries', 'closing.workbook', { year: 2026 }, { 'Decuma-Mandant': mandant, 'Accept-Language': 'en' })).body
  const texte = am.checks.flatMap((p: { text: string; posten: string[] }) => [p.text, ...p.posten]).join('\n')
  // every amount in English format with its currency: "EUR 1,379.10", never "1.379,10" or "5000.00"
  expect(texte).not.toMatch(/\d\.\d{3},\d{2}/)
  const betraege = [...texte.matchAll(/(EUR )?-?\d[\d,]*\.\d{2}\b/g)]
  expect(betraege.length).toBeGreaterThan(0)
  expect(betraege.filter((m) => !m[1]).map((m) => m[0])).toEqual([])
})

test('Eingang: Vorschläge auswählen und gemeinsam wie vorgeschlagen buchen; die Kategorie steht in der Zeile', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Sammel Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const k = (await api(page.request, 'queries', 'category.list', { date: new Date().toLocaleDateString('sv-SE') }, h)).body.entries.find((x: { schluessel: string }) => x.schluessel === 'buerobedarf')
  for (const brutto of ['119.00', '59.50']) {
    const bild = png()
    const tag = new Date().toLocaleDateString('sv-SE')
    await lesung(page.request, bild, {
      belegart: { wert: 'rechnung', zustand: 'gelesen' },
      aussteller: { wert: 'Papier Muster KG', zustand: 'gelesen' },
      belegdatum: { wert: tag, zustand: 'gelesen' },
      leistungsdatum: { wert: tag, zustand: 'gelesen' },
      brutto: { wert: brutto, zustand: 'gelesen' },
      zeilen: [{ kategorie: { wert: k.schluessel, zustand: 'gelesen' }, steuersatz: { wert: '19', zustand: 'gelesen' }, brutto: { wert: brutto, zustand: 'gelesen' } }],
    })
    await einliefern(page.request, mandant!, [bild])
  }
  const zustaende = async () => (await api(page.request, 'queries', 'inbox.list', {}, h)).body.rows.map((z: { state: string }) => z.state)
  await expect.poll(zustaende, { timeout: 20_000 }).toEqual(['vorgeschlagen', 'vorgeschlagen'])
  await page.goto('/#/eingang')
  await expect(page.getByRole('table').getByText(k.satz).first()).toBeVisible()
  await page.getByLabel('Alle 2 Vorschläge dieser Seite auswählen').check()
  await expect(page.getByText('2 werden gebucht wie vorgeschlagen, zusammen 178,50')).toBeVisible()
  await a11y(page)
  await page.getByRole('button', { name: 'Wie vorgeschlagen buchen' }).click()
  await expect(page.getByText('2 von 2 erledigt.')).toBeVisible()
})

test('Eingang: „alle auswählen“ wählt nur Vorschläge, die auf der Seite stehen; Vorschläge auf Seite 2 werden erst gezeigt (#49) @desktop', async ({ page }) => {
  await muster(page)
  const zeile = (i: number, state: string) => ({ case_id: `00000000-0000-4000-8000-${String(i).padStart(12, '0')}`, zeile: `Muster Lieferant ${i}`, state, amount: '10.00', beleg_ids: [], created_at: '2026-11-02T10:00:00Z', created_by: null, next_step: { code: state === 'vorgeschlagen' ? 'buchen' : 'beantworten', text: '' }, question_open: state === 'rueckfrage', seen: state === 'vorgeschlagen' ? `s${i}` : null })
  const alle = Array.from({ length: 30 }, (_, i) => zeile(i + 1, i < 27 ? 'rueckfrage' : 'vorgeschlagen'))
  await page.route('**/v1/queries/inbox.list', async (route) => {
    const b = route.request().postDataJSON()?.payload ?? {}
    const rows = b.filter?.state?.includes('vorgeschlagen') ? alle.filter((z) => z.state === 'vorgeschlagen') : alle
    const n = b.per_page ?? 25, s = b.page ?? 1
    await route.fulfill({ json: { all: 30, total: rows.length, page: s, per_page: n, rows: rows.slice((s - 1) * n, s * n) } })
  })
  await page.goto('/#/eingang')
  await expect(page.getByRole('link', { name: 'Muster Lieferant 1', exact: true })).toBeVisible()
  // page one shows no Vorschlag: nothing to select there, the way to see them is offered
  await expect(page.getByLabel(/Vorschläge dieser Seite auswählen/)).toHaveCount(0)
  await expect(page.getByText(/werden gebucht/)).toHaveCount(0)
  await page.getByRole('button', { name: 'Nur die 3 Vorschläge zeigen' }).click()
  await expect(page).toHaveURL(/f\.state=vorgeschlagen/)
  await page.getByLabel('Alle 3 Vorschläge dieser Seite auswählen').check()
  await expect(page.locator('input.wahl:checked')).toHaveCount(3)
  await expect(page.getByText('3 werden gebucht wie vorgeschlagen, zusammen 30,00')).toBeVisible()
})

test('Belege, Meldungen, Auswertungen, Rechnung, Konto: bezahlt-Spalte, Filter nach Art, Schalter der Abschlussbuchungen, Stand und Betrag im Kopf, was dem Jahresabschluss fehlt', async ({ page }) => {
  const mandant = await muster(page)
  await page.goto('/#/belege/alle')
  await expect(page.getByTestId('beleg-zahlung').first()).toBeVisible()

  await page.goto('/#/steuern/meldungen?f.art=zm')
  await expect(page.locator('tr[data-testid^="zeile-zm-"]').first()).toBeVisible()
  await expect(page.locator('tr[data-testid^="zeile-ustva-"]')).toHaveCount(0)

  await page.goto('/#/auswertungen/bilanz')
  const schalter = page.getByTestId('mit-abschluss')
  await expect(schalter).toBeChecked()
  const antwort = page.waitForRequest((r) => r.url().includes('report.balance_sheet') && r.postData()?.includes('"ohne_abschlussbuchungen":true') === true)
  await schalter.uncheck()
  await antwort
  await expect(page).toHaveURL(/oa=1/)

  const re = (await api(page.request, 'queries', 'invoice.list', { filter: { state: ['ueberfaellig', 'bezahlt', 'ausgestellt'] } }, { 'Decuma-Mandant': mandant })).body.rows[0]
  await page.goto(`/#/einnahmen/rechnungen/${re.invoice_id}`)
  const kopf = page.getByRole('dialog').locator('.sheet-head')
  await expect(kopf.getByTestId('brutto')).toBeVisible()
  await expect(kopf.getByTestId('zustand')).toBeVisible()
  await keinQuerscrollen(page)

  await page.goto('/#/konto/unternehmen')
  await expect(page.getByTestId('bereit-jahresabschluss')).toBeVisible()
})
