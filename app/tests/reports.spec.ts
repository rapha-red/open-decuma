// Reports 1 in the browser (#129): the drill-down from the Übersicht to the Beleg and back with the
// period kept, the report screens at 390 and 1280 px, Verlauf, search. On the seeded Muster GmbH
// (read only, apart from one API-Schlüssel and one Kostenstelle per run); the figures themselves are
// proven by the golden tests of the instance. The `origins` fixture fails a test whose app requested
// another origin, also while a chart is shown.
import { test, expect, a11y, keinQuerscrollen, api, konto, faktorAn } from './hilfe'
import type { Page } from '@playwright/test'

const JAHR = 'von=2026-01-01&bis=2026-12-31'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.list')
  return m.body.rows.find((x: { display_name: string }) => x.display_name === 'Muster GmbH').mandant_id as string
}

test('Drill-down: Übersicht, Kennzahl Umsatz, GuV-Position, Konto, Buchung, Beleg und zurück zur Übersicht mit demselben Zeitraum @smoke', async ({ page, isMobile }) => {
  await muster(page)
  await page.goto(`/#/auswertungen/uebersicht?zr=eigen&${JAHR}`)
  await expect(page.getByTestId('kz-umsatz')).toBeVisible()
  // On the phone a chart is a list of rows with the value in the row; on the desktop the bars.
  await expect(page.locator('.plot')).toHaveCount(isMobile ? 0 : 2)
  if (isMobile) await expect(page.locator('.hrows a').first()).toContainText('€')
  await a11y(page)
  await keinQuerscrollen(page)

  await page.getByTestId('kz-umsatz').click()
  await expect(page).toHaveURL(new RegExp(`#/auswertungen/guv\\?.*${JAHR}`))
  const guv = page.locator('.baum')
  await guv.getByRole('button', { name: 'Umsatzerlöse auf- oder zuklappen' }).click()
  await guv.locator('a.konto').first().click()
  await expect(page).toHaveURL(new RegExp(`#/auswertungen/guv/\\d+\\?.*${JAHR}`))
  const blatt = page.getByRole('dialog')
  await expect(blatt.getByTestId('endsaldo')).toBeVisible()
  await a11y(page)

  await blatt.locator('tbody a').first().click()
  await expect(page).toHaveURL(/#\/auswertungen\/guv\/\d+\/bu-\d+\?/)
  const buchung = page.getByRole('dialog')
  await expect(buchung.getByRole('table', { name: 'Buchungszeilen' })).toBeVisible()
  await buchung.getByRole('link', { name: /^Beleg / }).first().click()
  await expect(page).toHaveURL(/#\/auswertungen\/guv\/\d+\/bu-\d+\/beleg\?/)
  await expect(page.getByRole('dialog')).toBeVisible()
  await a11y(page)

  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await expect(page).toHaveURL(new RegExp(`#/auswertungen/guv\\?.*${JAHR}`))
  await page.getByRole('navigation', { name: 'Auswertungen' }).getByRole('link', { name: 'Übersicht' }).click()
  await expect(page).toHaveURL(new RegExp(`#/auswertungen/uebersicht\\?.*${JAHR}`))
  await expect(page.getByTestId('zeitraum')).toContainText('01.01.2026')
})

test('Berichte: Bilanz klappt zu Konten auf, Alle aufklappen, geprüft, die Positionsspalte bleibt lesbar breit; SuSa, BWA, Kostenstellen, Liquidität und Offene Posten ohne Querscrollen, ein leerer Zeitraum sagt es, Offene Posten filtert nach Alter', async ({ page, isMobile }) => {
  await muster(page)
  await page.goto(`/#/auswertungen/bilanz?zr=eigen&${JAHR}`)
  await expect(page.getByTestId('bilanz-check')).toHaveText('Aktiva = Passiva: geprüft')
  const spalte = page.locator('.baum .pos > .first').first()
  await expect(spalte).toBeVisible()
  // two trees side by side from 1280 px: the comparison stands under the value, the position keeps its width
  if (!isMobile) expect((await spalte.boundingBox())!.width).toBeGreaterThan(200)
  await expect(page.locator('.baum a.konto')).toHaveCount(0)
  await page.getByRole('button', { name: 'Alle aufklappen' }).click()
  await expect(page.locator('.baum a.konto').first()).toBeVisible()
  await expect(page.getByRole('button', { name: 'Alle zuklappen' })).toHaveAttribute('aria-pressed', 'true')
  await a11y(page)
  await keinQuerscrollen(page)

  // The sums of the SuSa: reports.rs the_seeded_year_reports_exports_and_liquiditaet.
  await page.goto(`/#/auswertungen/susa?zr=eigen&${JAHR}`)
  await expect(page.getByTestId('susa-soll')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  // The export is the same query with a format, produced by the instance.
  await page.getByRole('button', { name: 'Exportieren' }).click()
  const [datei] = await Promise.all([page.waitForEvent('download'), page.getByRole('button', { name: 'Excel' }).click()])
  expect(datei.suggestedFilename()).toMatch(/\.xlsx$/)

  for (const tab of ['bwa', 'kostenstellen', 'liquiditaet', 'offene-posten']) {
    await page.goto(`/#/auswertungen/${tab}?zr=eigen&${JAHR}`)
    await expect(page.locator('.page h1')).toHaveText('Auswertungen')
    await expect(page.locator('.baum, table').first()).toBeVisible()
    await a11y(page)
    await keinQuerscrollen(page)
  }
  await page.goto('/#/auswertungen/liquiditaet')
  await expect(page.getByTestId('letzte-bankdaten')).toContainText('Stand der Bankdaten')

  await page.goto('/#/auswertungen/bwa?zr=eigen&von=2026-11-01&bis=2026-11-30')
  await expect(page.getByTestId('bericht-leer')).toContainText('keine Buchungen')
  await page.goto('/#/auswertungen/offene-posten')
  await page.getByRole('button', { name: /über 90 Tage/ }).click()
  await expect(page).toHaveURL(/f\.altersklasse=ueber_90/)
})

test('Ohne Bilanz: eine Personengesellschaft ohne Gewinnermittlung hat keine Tabs GuV und Bilanz @desktop', async ({ page }) => {
  await konto(page)
  const m = await api(page.request, 'commands', 'mandant.create', { display_name: 'Muster und Partner GbR', mandantenart: 'personengesellschaft', rechtsform: 'gbr' })
  expect(m.status, JSON.stringify(m.body)).toBe(200)
  await page.goto('/#/auswertungen/uebersicht')
  const tabs = page.getByRole('navigation', { name: 'Auswertungen' })
  await expect(tabs.getByRole('link', { name: 'SuSa' })).toBeVisible()
  await expect(tabs.getByRole('link', { name: 'GuV' })).toHaveCount(0)
  await expect(tabs.getByRole('link', { name: 'Bilanz' })).toHaveCount(0)
})

test('Verlauf: Korrektur der Belegdaten mit alt, neu und Begründung; Filter API-Schlüssel; Kette prüfen', async ({ page }) => {
  await muster(page)
  await page.goto('/#/verlauf?q=korrigiert')
  await page.getByRole('link', { name: 'Belegdaten korrigiert' }).click()
  const d = page.getByRole('dialog')
  await expect(d.getByTestId('begruendung')).toContainText('320,00 statt 300,00')
  await expect(d.getByRole('table', { name: 'Änderung' })).toContainText('300.00')
  await expect(d.getByRole('table', { name: 'Änderung' })).toContainText('320.00')
  await a11y(page)
  await d.getByRole('button', { name: 'Schließen' }).click()

  // An API-Schlüssel needs the second factor of the person: an own Account, not the shared seed.
  await page.context().clearCookies()
  const { mandant } = await konto(page, { mandant: 'Verlauf Muster GmbH' })
  await faktorAn(page.request)
  const k = await api(page.request, 'commands', 'api_key.create', { name: 'Shop', approval_classes: ['ledger_write'] }, { 'Decuma-Mandant': mandant! })
  expect(k.status, JSON.stringify(k.body)).toBe(200)
  const r = await page.request.post('/v1/commands/cost_center.create', { headers: { Authorization: `Bearer ${k.body.token}`, 'Content-Type': 'application/json' }, data: { payload: { number: '100', name: 'Shop' } } })
  expect(r.status(), await r.text()).toBe(200)
  await page.goto('/#/verlauf?f.actor_art=api_schluessel')
  await page.reload()
  const rows = page.getByRole('table', { name: 'Verlauf' }).locator('tbody tr')
  await expect(rows.first()).toBeVisible()
  for (const row of await rows.all()) await expect(row).toContainText('API-Schlüssel')
  await page.getByRole('button', { name: 'Kette prüfen' }).click()
  await expect(page.getByTestId('kette')).toContainText('Kette intakt')
  await keinQuerscrollen(page)
})

// The search (#238). Ranking and Mandant boundary: reports.rs search_cases, search_stays_in_the_mandant.
test('Suche: Strg+K öffnet sie auf jedem Bildschirm, bedienbar nur mit der Tastatur; BWA führt zur BWA', async ({ page, isMobile }) => {
  await muster(page)
  const dialog = page.getByRole('dialog', { name: 'Suche' })
  for (const pfad of ['/#/startseite', '/#/eingang', '/#/belege/alle', '/#/einnahmen/rechnungen', '/#/ausgaben/uebersicht', '/#/auswertungen/susa', '/#/steuern/fristen', '/#/konto/team', '/#/verlauf']) {
    await page.goto(pfad)
    await page.locator('main h1').first().waitFor()
    await page.keyboard.press('Control+k')
    await expect(dialog).toBeVisible()
    await expect(dialog.getByRole('combobox')).toBeFocused()
    await page.keyboard.press('Escape')
    await expect(dialog).toHaveCount(0)
  }
  // keyboard alone: type, the first hit is selected, arrows move, Enter opens
  await page.keyboard.press('Control+k')
  await page.keyboard.type('BWA')
  const erste = dialog.getByRole('option').first()
  await expect(erste).toHaveText(/BWA/)
  await expect(erste).toHaveAttribute('aria-selected', 'true')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('ArrowUp')
  await page.keyboard.press('Enter')
  await expect(page).toHaveURL(/#\/auswertungen\/bwa/)
  await expect(dialog).toHaveCount(0)
  // the trigger of the top line (the icon on the phone); an empty result says what is searched
  await page.getByRole('button', { name: isMobile ? 'Suche' : /Suchen/ }).first().click()
  await expect(dialog).toBeVisible()
  await page.keyboard.type('Krypto Wallet verbinden')
  await expect(dialog.getByTestId('such-leer')).toContainText('Kein Treffer')
  await page.keyboard.press('Escape')

  // the page #/suche is the same component: an amount in German notation finds Buchungen
  await page.goto('/#/suche/320,00')
  await expect(page.getByText(/^Buchungen \d+$/)).toBeVisible()
  await page.getByRole('listbox', { name: 'Suche' }).getByRole('option').first().click()
  await expect(page).toHaveURL(/#\/(auswertungen\/journal|belege\/alle)\//)
})
