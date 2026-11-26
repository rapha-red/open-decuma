// The screens round of 2026-11-24 (prototype c961a49 to 0a194a5) in the browser: the Kassenbuch,
// a Rückfrage without a Beleg, the capture of a Kategorie that asks for the tax. Each runs at 390 px
// and at 1280 px.
import { test, expect, a11y, api, konto, keinQuerscrollen } from './hilfe'

const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

test('Kassenbuch: Kasse hinzufügen, Geldtransit eintragen, Kassensturz mit Differenz als Eintrag', async ({ page }) => {
  await konto(page, { mandant: 'Kasse Muster GmbH' })
  await page.goto('/#/ausgaben/kasse')
  await expect(page.getByRole('heading', { name: 'Kasse hinzufügen' })).toBeVisible()
  await page.getByLabel('Anfangsbestand').fill('100,00')
  await page.getByRole('button', { name: 'Kasse hinzufügen' }).click()
  await expect(page.getByTestId('kassenbestand')).toHaveText('100,00 €')
  // A GmbH has no Privatentnahme: only the Geldtransit is offered here.
  await expect(page.getByLabel('Art').locator('option')).toHaveText(['Geldtransit (Bank)'])
  await page.getByLabel('Richtung').selectOption({ label: 'Auf das Bankkonto eingezahlt' })
  await page.getByLabel('Betrag').fill('30,00')
  await page.getByRole('button', { name: 'Eintragen' }).click()
  await expect(page.getByTestId('kassenbestand')).toHaveText('70,00 €')
  await expect(page.getByTestId('kassenbuch-eintrag')).toHaveCount(1)
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('link', { name: 'Kassensturz' }).click()
  await page.getByLabel('Gezählt').fill('60,00')
  await page.getByRole('button', { name: 'Vergleichen' }).click()
  await expect(page.getByTestId('differenz')).toHaveText('-10,00 €')
  await page.getByRole('button', { name: 'Vorschlag eintragen' }).click()
  await expect(page.getByTestId('kassenbestand')).toHaveText('60,00 €')
  await expect(page.getByTestId('kassenbuch-eintrag').filter({ hasText: 'Kassendifferenz' })).toHaveCount(1)
})

test('Rückfrage ohne Beleg: Anfangssaldo in deutscher Schreibweise, kein leeres Belegformular, beantwortet ohne Fehler', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Saldo Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  const k = await api(page.request, 'commands', 'bankkonto.anlegen', { name: 'Geschäftskonto', iban: `DE00${'7'.padStart(18, '0')}`, anfangssaldo: '22856.20', eroeffnet_am: '2026-09-15' }, { ...h, 'Accept-Language': 'de' })
  ok(k)
  const w = (k.body as { warnungen: { code: string; text: string }[] }).warnungen
  expect(w.find((x) => x.code === 'anfangssaldo_nicht_gebucht')?.text).toContain('22.856,20 €')
  const l = await api(page.request, 'queries', 'eingang.liste', {}, h)
  const v = (l.body as { zeilen: { vorgang_id: string; zustand: string }[] }).zeilen.find((z) => z.zustand === 'rueckfrage')!
  await page.goto(`/#/eingang/${v.vorgang_id}`)
  await expect(page.getByText('am 15.09.2026 ist nicht gebucht')).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Belegdaten' })).toHaveCount(0)
  await expect(page.getByText('Rückfrage · du')).toHaveCount(0)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: /Ich erfasse das Jahr ab Beginn/ }).click()
  await expect(page.getByText('Rückfrage beantwortet')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Ohne Buchung erledigen' })).toHaveCount(0)
})

test('Erfassen: eine Kategorie, die nach der Steuer fragt, bucht erst mit der Antwort und zeigt bis dahin nur brutto', async ({ page }) => {
  await konto(page, { mandant: 'Porto Muster GmbH' })
  await page.goto('/#/eingang/neu')
  await page.getByRole('dialog').getByLabel('Kategorie').selectOption({ label: 'Porto und Versand' })
  const frage = page.getByTestId('nachfrage')
  await expect(frage).toContainText('Decuma bucht erst mit deiner Antwort')
  await expect(page.getByLabel('Netto')).toHaveCount(0)
  await page.getByLabel('Brutto').fill('11,90')
  await expect(page.getByRole('button', { name: 'Passt, buchen' })).toBeDisabled()
  await frage.getByRole('button', { name: '19 %' }).click()
  await expect(page.getByLabel('Netto')).toHaveValue('10,00')
  await expect(page.getByRole('button', { name: 'Passt, buchen' })).toBeEnabled()
  await a11y(page)
})
