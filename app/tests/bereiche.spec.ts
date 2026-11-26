// UI round 2 in the browser: the Übersicht of Einnahmen and Ausgaben, the Eingangsrechnungen, the
// Eingang with Kategorie and the bulk booking of Vorschläge, the paid column of the Belege, the
// Meldungen by kind, the switch of the closing entries, the Rechnung head and the company card.
// On the seeded Muster GmbH (read only) except the bulk booking, which uses a new Mandant.
import { test, expect, a11y, keinQuerscrollen, api, konto, einliefern, lesung, png } from './hilfe'
import type { Page } from '@playwright/test'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.liste')
  return m.body.zeilen.find((x: { anzeigename: string }) => x.anzeigename === 'Muster GmbH').mandant_id as string
}

test('Ausgaben und Einnahmen: die Übersicht zeigt das Jahr bis heute und das Offene, die Eingangsrechnungen nur erhaltene Rechnungen', async ({ page }) => {
  await muster(page)
  await page.goto('/#/ausgaben')
  await expect(page).toHaveURL(/#\/ausgaben\/uebersicht$/)
  await expect(page.getByTestId('bu-summe')).toContainText('€')
  await expect(page.getByTestId('bu-offen')).toContainText('€')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('navigation', { name: 'Ausgaben' }).getByRole('link', { name: 'Eingangsrechnungen' }).click()
  await expect(page.getByTestId('er-zahlung').first()).toBeVisible()
  // The Muster GmbH's own invoices (AR-…) are Einnahmen, never Eingangsrechnungen.
  await expect(page.getByRole('table')).not.toContainText('AR-2026-')
  await page.goto('/#/einnahmen')
  await expect(page.getByTestId('bu-summe')).toContainText('Erträge')
})

test('Eingang: Vorschläge auswählen und gemeinsam wie vorgeschlagen buchen; die Kategorie steht in der Zeile', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Sammel Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const k = (await api(page.request, 'queries', 'kategorie.liste', { datum: new Date().toLocaleDateString('sv-SE') }, h)).body.eintraege.find((x: { schluessel: string }) => x.schluessel === 'buerobedarf')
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
  const zustaende = async () => (await api(page.request, 'queries', 'eingang.liste', {}, h)).body.zeilen.map((z: { zustand: string }) => z.zustand)
  await expect.poll(zustaende, { timeout: 20_000 }).toEqual(['vorgeschlagen', 'vorgeschlagen'])
  await page.goto('/#/eingang')
  await expect(page.getByRole('table').getByText(k.satz).first()).toBeVisible()
  await page.getByLabel('Alle Vorschläge dieser Seite auswählen').check()
  await expect(page.getByText('2 ausgewählt')).toBeVisible()
  await a11y(page)
  await page.getByRole('button', { name: 'Wie vorgeschlagen buchen' }).click()
  await expect(page.locator('.toast')).toContainText('2 gebucht.')
  await expect.poll(zustaende).toEqual(['gebucht', 'gebucht'])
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
  const antwort = page.waitForRequest((r) => r.url().includes('bericht.bilanz') && r.postData()?.includes('"ohne_abschlussbuchungen":true') === true)
  await schalter.uncheck()
  await antwort
  await expect(page).toHaveURL(/oa=1/)

  const re = (await api(page.request, 'queries', 'rechnung.liste', { filter: { zustand: ['ueberfaellig', 'bezahlt', 'ausgestellt'] } }, { 'Decuma-Mandant': mandant })).body.zeilen[0]
  await page.goto(`/#/einnahmen/rechnungen/${re.rechnung_id}`)
  const kopf = page.getByRole('dialog').locator('.sheet-head')
  await expect(kopf.getByTestId('brutto')).toBeVisible()
  await expect(kopf.getByTestId('zustand')).toBeVisible()
  await keinQuerscrollen(page)

  await page.goto('/#/konto/unternehmen')
  await expect(page.getByTestId('bereit-jahresabschluss')).toBeVisible()
})
