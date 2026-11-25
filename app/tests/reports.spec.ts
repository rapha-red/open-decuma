// Reports 1 in the browser (#129): the drill-down from the Übersicht to the Beleg and back with the
// period kept, the report screens at 390 and 1280 px, Verlauf, search. On the seeded Muster GmbH
// (read only, apart from one API-Schlüssel and one Kostenstelle per run); the figures themselves are
// proven by the golden tests of the instance. The `origins` fixture fails a test whose app requested
// another origin, also while a chart is shown.
import { test, expect, a11y, keinQuerscrollen, api, konto, faktorAn } from './hilfe'
import type { Page } from '@playwright/test'

const JAHR = 'von=2026-01-01&bis=2026-12-31'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.liste')
  return m.body.zeilen.find((x: { anzeigename: string }) => x.anzeigename === 'Muster GmbH').mandant_id as string
}

test('Drill-down: Übersicht, Kennzahl Umsatz, GuV-Position, Konto, Buchung, Beleg und zurück zur Übersicht mit demselben Zeitraum', async ({ page, isMobile }) => {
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

test('Berichte: Bilanz klappt zu Konten auf, Alle aufklappen, geprüft; SuSa, BWA, Kostenstellen, Liquidität und Offene Posten ohne Querscrollen', async ({ page }) => {
  await muster(page)
  await page.goto(`/#/auswertungen/bilanz?zr=eigen&${JAHR}`)
  await expect(page.getByTestId('bilanz-check')).toHaveText('Aktiva = Passiva: geprüft')
  await expect(page.locator('.baum a.konto')).toHaveCount(0)
  await page.getByRole('button', { name: 'Alle aufklappen' }).click()
  await expect(page.locator('.baum a.konto').first()).toBeVisible()
  await expect(page.getByRole('button', { name: 'Alle zuklappen' })).toHaveAttribute('aria-pressed', 'true')
  await a11y(page)
  await keinQuerscrollen(page)

  await page.goto(`/#/auswertungen/susa?zr=eigen&${JAHR}`)
  // Sum check by the test: Soll equals Haben in the SuSa.
  await expect(page.getByTestId('susa-soll')).toHaveText(await page.getByTestId('susa-haben').textContent() ?? '')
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
})

test('Ohne Bilanz: eine Personengesellschaft ohne Gewinnermittlung hat keine Tabs GuV und Bilanz', async ({ page }) => {
  await konto(page)
  const m = await api(page.request, 'commands', 'mandant.anlegen', { anzeigename: 'Muster und Partner GbR', mandantenart: 'personengesellschaft', rechtsform: 'gbr' })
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
  const k = await api(page.request, 'commands', 'api_schluessel.anlegen', { bezeichnung: 'Shop', freigabeklassen: ['ledger_write'] }, { 'Decuma-Mandant': mandant! })
  expect(k.status, JSON.stringify(k.body)).toBe(200)
  const r = await page.request.post('/v1/commands/kostenstelle.anlegen', { headers: { Authorization: `Bearer ${k.body.token}`, 'Content-Type': 'application/json' }, data: { payload: { nummer: '100', bezeichnung: 'Shop' } } })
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

test('Suche: Enter im Feld der Shell führt zu #/suche/<text>; Vorgang nach Name und Buchung nach Betrag; nichts aus einem anderen Mandanten', async ({ page, isMobile }) => {
  await muster(page)
  await page.goto('/#/startseite')
  if (isMobile) await page.getByRole('link', { name: 'Suche', exact: true }).click()
  const feld = isMobile ? page.locator('#su-q') : page.locator('nav.side').getByRole('searchbox')
  await feld.fill('Versicherung Muster')
  await feld.press('Enter')
  await expect(page).toHaveURL(/#\/suche\/Versicherung%20Muster$/)
  await expect(page.getByRole('heading', { name: /Vorgänge/ })).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  await page.goto('/#/suche/320,00')
  await expect(page.getByRole('heading', { name: /Buchungen/ })).toBeVisible()
  await page.locator('.treffer a').first().click()
  await expect(page).toHaveURL(/#\/(auswertungen\/journal|eingang|belege\/alle)\//)

  // Another Account with its own Mandant finds nothing of the Muster GmbH.
  await page.context().clearCookies()
  await konto(page, { mandant: 'Andere Muster GmbH' })
  await page.goto('/#/suche/Versicherung%20Muster')
  await page.reload()
  await expect(page.getByTestId('such-stand')).toContainText('Kein Treffer')
})

test('Bilanz und Zeitraum ohne Buchungen: die Positionsspalte bleibt lesbar breit, ein leerer Zeitraum sagt es, Offene Posten filtert nach Alter', async ({ page, isMobile }) => {
  await muster(page)
  await page.goto(`/#/auswertungen/bilanz?zr=eigen&${JAHR}`)
  const spalte = page.locator('.baum .pos > .first').first()
  await expect(spalte).toBeVisible()
  // two trees side by side from 1280 px: the comparison stands under the value, the position keeps its width
  if (!isMobile) expect((await spalte.boundingBox())!.width).toBeGreaterThan(200)
  await keinQuerscrollen(page)

  await page.goto('/#/auswertungen/bwa?zr=eigen&von=2026-11-01&bis=2026-11-30')
  await expect(page.getByTestId('bericht-leer')).toContainText('keine Buchungen')

  await page.goto('/#/auswertungen/offene-posten')
  await page.getByRole('button', { name: /über 90 Tage/ }).click()
  await expect(page).toHaveURL(/f\.altersklasse=ueber_90/)
  await a11y(page)
})
