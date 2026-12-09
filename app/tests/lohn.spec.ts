// Lohn: the main path (set-up with the one Betriebsstätte, a person, the month settled, Lohnkonto,
// Lohnsteuer-Anmeldung released with the second factor and recorded as transmitted), and the
// Rückfrage on Kennzahl 86 when the staff changes within a quarter. Synthetic Muster GmbH.
import { test, expect, api, konto, stepUp, a11y, keinQuerscrollen } from './hilfe'
import type { Page } from '@playwright/test'

async function mandant(page: Page) {
  const { mandant } = await konto(page, { mandant: 'Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  await api(page.request, 'commands', 'master_data.set', { steuernummer: '000/000/00000', finanzamt: 'Finanzamt Musterstadt' }, h) // leakguard: allow
  const kk = await api(page.request, 'commands', 'krankenkasse.create', { valid_from: '2026-01-01', name: 'Muster-Krankenkasse', betriebsnummer: '00000001', sitz_land: 'NW', zusatzbeitragssatz: '2.90', umlagesatz_u1: '2.00', umlagesatz_u2: '0.50' }, h)
  expect(kk.status, JSON.stringify(kk.body)).toBe(200)
  return { h, kk: kk.body.krankenkasse_id as string }
}

const stand = (kk: string, beginn: string, lohn: string) => ({
  kind: 'angestellte', start: beginn, arbeitslohn: lohn, elstam_abgerufen_am: beginn,
  lohnsteuer: { steuerklasse: 1, kinderfreibetraege: '0', private_basisbeitraege_monat: '0' },
  sv: { krankenversicherung: 'pflicht', rentenversicherung: true, arbeitslosenversicherung: true, kinderlos_ueber_23: true },
  krankenkasse_id: kk,
})

test('Lohn: Einrichtung, Person, Monat abrechnen, Lohnkonto, Lohnsteuer-Anmeldung freigeben und vermerken', async ({ page }) => {
  const { h } = await mandant(page)
  await page.goto('/#/lohn/meldungen')
  // the set-up states one Betriebsstätte, preset with the Mandant's Finanzamt and Steuernummer
  await expect(page.getByText('Eine zweite kannst du nicht anlegen')).toBeVisible()
  await expect(page.getByLabel('Finanzamt der Betriebsstätte')).toHaveValue('Finanzamt Musterstadt')
  await expect(page.getByLabel('Steuernummer für die Lohnsteuer')).toHaveValue('000/000/00000') // leakguard: allow
  await page.getByLabel('Land der Betriebsstätte').selectOption('NW')
  await page.getByLabel('Lohnsteuer-Anmeldungszeitraum').selectOption('monat')
  await page.getByLabel('Gültig ab').fill('2026-01-01')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByText('Gilt ab 01.01.2026')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  // a person through the form
  await page.goto('/#/lohn/beschaeftigte/neu')
  const s = page.getByRole('dialog')
  await s.getByLabel('Name').fill('Anna Beispiel')
  await s.getByLabel('Beginn').fill('2026-01-01')
  await s.getByLabel('Fester Arbeitslohn im Monat').fill('5.000')
  await s.getByLabel('Kirchensteuer').selectOption('ev')
  await s.getByLabel('Merkmale abgerufen am').fill('2026-01-05')
  await s.getByRole('combobox', { name: 'Krankenkasse', exact: true }).selectOption({ label: 'Muster-Krankenkasse' })
  await s.getByLabel('Kinderlos und älter als 23').check()
  await a11y(page)
  await s.getByRole('button', { name: 'Person anlegen' }).click()
  await expect(page.getByRole('dialog')).toContainText('Personalnummer 1')
  await expect(page.getByTestId('bgr')).toHaveText('1-1-1-1')
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await expect(page.getByRole('link', { name: 'Anna Beispiel' })).toBeVisible()
  await keinQuerscrollen(page)

  // January: preview, settle, the Lohnkonto of the year
  await page.goto('/#/lohn/abrechnungen?monat=2026-01')
  await expect(page.getByTestId('monat')).toHaveText('Januar 2026')
  await expect(page.getByTestId('summe-netto')).toHaveText('3.059,68 €')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Monat abrechnen' }).click()
  await expect(page.getByTestId('lauf-stand')).toContainText('Abgerechnet')
  await page.getByRole('link', { name: 'Anna Beispiel' }).click()
  await expect(page.getByRole('dialog')).toContainText('Lohnkonto 2026: Anna Beispiel')
  await expect(page.getByTestId('konto-summe-lohnsteuer')).toHaveText('782,41 €')
  await expect(page.getByTestId('aufbewahren')).toContainText('31.12.2032')
  await a11y(page)
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  // the Entgeltbescheinigung stored with the run lacks items of § 1 EBV (no address, Steuer-ID, ...):
  // not handed out, the refusal names them and the next step; in the Dokumente it is a draft
  await page.getByTestId('schein-link').click()
  await expect(page.getByRole('dialog')).toContainText('fehlen Angaben nach § 1 EBV: Anschrift des Arbeitgebers')
  await expect(page.getByRole('dialog')).toContainText('Trag die Angaben bei der Person ein')
  await expect(page.getByTestId('eb-pdf')).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('dialog').getByRole('button', { name: 'Schließen' }).click()
  await page.goto('/#/lohn/dokumente?jahr=2026')
  await expect(page.getByTestId('dokument')).toHaveCount(2)
  await expect(page.getByTestId('dokument').filter({ hasText: 'Entgeltbescheinigung' })).toContainText('Entwurf, Angaben fehlen')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.goto('/#/lohn/abrechnungen?monat=2026-01')

  // the Anmeldung of January: Kennzahlen without a Rückfrage, Freigabe with the second factor
  await page.getByRole('link', { name: 'Zur Lohnsteuer-Anmeldung' }).click()
  await page.getByRole('link', { name: 'Lohnsteuer-Anmeldung Januar 2026' }).click()
  await expect(page.getByTestId('kz-86')).toHaveText('1')
  await expect(page.getByTestId('kz-42')).toHaveText('782,41 €')
  await expect(page.getByTestId('kz86')).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('link', { name: 'Prüfen und freigeben' }).click()
  await expect(page.getByTestId('hash')).toBeVisible()
  await page.getByLabel('Ich habe die Werte geprüft. Sie sind richtig und vollständig.').check()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' }).click()
  await stepUp(page)
  await expect(page.getByTestId('eingabeblatt')).toContainText('000/000/00000') // leakguard: allow
  await page.getByLabel('Transferticket').fill('et-muster-lsta-0001')
  await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
  await expect(page.getByTestId('transferticket')).toHaveText('et-muster-lsta-0001')

  // January 2027: the Lohnsteuer follows the PAP 2026 under the transition and is marked once the
  // Kirchensteuer rate of 2027 is confirmed; values of 2027 not final yet read "nicht berechnet", never
  // 0,00 €, and the month cannot be settled (the instance refuses it as well)
  await page.goto('/#/lohn/abrechnungen?monat=2027-01')
  await expect(page.getByText('Kirchensteuersatz für 2027 bestätigen')).toBeVisible()
  expect((await api(page.request, 'commands', 'payroll.confirm_kirchensteuer_rate', { year: 2027, satz: '9' }, h)).status).toBe(200)
  await page.reload()
  await expect(page.getByTestId('lauf-hinweis')).toContainText('§ 41c EStG')
  await expect(page.getByTestId('summe-netto')).toHaveText('nicht berechnet')
  await expect(page.getByRole('button', { name: 'Monat abrechnen' })).toBeDisabled()
})

// A typed rate reads "1.5" and "1,5" alike, never 15; "5.000" above is five thousand (German grouping).
test('Lohn: Sätze der Krankenkasse mit Punkt oder Komma', async ({ page }) => {
  const { h, kk } = await mandant(page)
  await page.goto('/#/lohn/beschaeftigte')
  const d = page.locator('details', { has: page.locator('summary', { hasText: 'Krankenkasse anlegen' }) })
  await d.locator('summary').click()
  await d.getByLabel('Name').fill('Zweite Kasse')
  await d.getByLabel('Betriebsnummer der Krankenkasse').fill('00000002')
  await d.getByLabel('Land der Hauptverwaltung (Kürzel)').fill('NW')
  await d.getByLabel('Zusatzbeitragssatz in Prozent').fill('1.5')
  await d.getByLabel('Umlagesatz U1 in Prozent').fill('1,5')
  await d.getByLabel('Umlagesatz U2 in Prozent').fill('0.25')
  await d.getByRole('button', { name: 'Krankenkasse anlegen' }).click()
  await expect(page.locator('li.kk', { hasText: 'Zweite Kasse' })).toContainText('Zusatzbeitrag 1,50 % · U1 1,50 % · U2 0,25 %')
  // the ELStAM form reads and shows German numbers: "1.200,50" is 1200.50, shown as 1.200,50 € and 1200,50 (#22)
  const p = await api(page.request, 'commands', 'employee.create', { name: 'Anna Beispiel', valid_from: '2026-01-01', stand: stand(kk, '2026-01-01', '3000.00') }, h)
  expect(p.status, JSON.stringify(p.body)).toBe(200)
  await page.goto(`/#/lohn/beschaeftigte/${p.body.employee_id}`)
  await page.reload() // the list was read before the person existed
  const el = page.getByTestId('elstam')
  await el.locator('summary').click()
  await el.getByTestId('fb-jahr').fill('1.200,50')
  await el.getByRole('button', { name: 'Abruf eintragen' }).click()
  await expect(page.getByTestId('freibetrag')).toHaveText('1.200,50 €')
  await expect(el.getByTestId('fb-jahr')).toHaveValue('1200,50')
})

test('Lohn: wechselt die Belegschaft im Quartal, wartet die Freigabe auf die Zahl der Arbeitnehmer', async ({ page }) => {
  const { h, kk } = await mandant(page)
  await api(page.request, 'commands', 'payroll.set_settings', { valid_from: '2026-01-01', settings: { land: 'NW', u1_pflichtig: true, anmeldungszeitraum: 'vierteljahr' } }, h)
  for (const [name, beginn] of [['Anna Beispiel', '2026-01-01'], ['Erika Beispiel', '2026-02-01']]) {
    const a = await api(page.request, 'commands', 'employee.create', { name, valid_from: beginn, stand: stand(kk, beginn, '3000.00') }, h)
    expect(a.status, JSON.stringify(a.body)).toBe(200)
  }
  for (const [monat, tag] of [['2026-01', '2026-01-30'], ['2026-02', '2026-02-27'], ['2026-03', '2026-03-30']]) {
    expect((await api(page.request, 'commands', 'payroll_run.finalize', { month: monat, lohnzahlung: tag }, h)).status).toBe(200)
  }
  await page.goto('/#/lohn/meldungen/lsta-2026-Q1')
  const r = page.getByTestId('kz86')
  await expect(r).toContainText('Arbeitnehmer am Ende des Zeitraums: 2')
  await expect(r).toContainText('Alle, die im Zeitraum beschäftigt waren: 2')
  await expect(r).toContainText('Alle, die im Zeitraum Lohn bekommen haben: 2')
  await expect(page.getByTestId('kz-86')).toHaveText('–')
  await expect(page.getByRole('button', { name: 'Prüfen und freigeben' })).toBeDisabled()
  await a11y(page)
  await keinQuerscrollen(page)
  // Three equal counts: one button, and another count can be typed (UI check).
  await expect(r.getByRole('button', { name: '2 bestätigen' })).toHaveCount(1)
  await r.getByLabel('Andere Zahl').fill('3')
  await r.getByRole('button', { name: 'Zahl bestätigen' }).click()
  await expect(page.getByTestId('kz-86')).toHaveText('3')
  await expect(r.getByRole('button', { name: '2 bestätigen' })).toHaveAttribute('aria-pressed', 'false')
  await expect(page.getByRole('link', { name: 'Prüfen und freigeben' })).toBeVisible()
})
