// Filing 1 in the browser: the Umsatzsteuer-Voranmeldung December 2026 from the Meldung through the
// Freigabe, the input sheet and the Transferticket; "freigegeben, noch nicht übermittelt" on every
// screen; the Berichtigung; "extern abgegeben"; the Rückfrage about the Organkreis; Einstellungen.
// The instance of this file runs with its clock set to 5 January 2027 and the browser with the same
// day, so no test depends on the wall clock. Every test runs at 390 px and at 1280 px.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, pdf, einliefern, faktorAn, totp, PASSWORT } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-01-05T09:00:00Z'
const M = 'ustva-2026-12'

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

/** With the flag `eric` off nothing rendered mentions a certificate or the official library. */
async function keinZertifikat(page: Page) {
  expect(await page.locator('body').innerText()).not.toMatch(/zertifikat|certificate|\bERiC\b|offizielle Bibliothek|official library/i)
}

type H = Record<string, string>
const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

/** One Buchung through the capture of a Beleg: a sale or an expense at 19 percent. */
async function buchen(page: Page, mandant: string, richtung: 'einnahme' | 'ausgabe', netto: string, tag: string) {
  const h = { 'Decuma-Mandant': mandant }
  const k: { schluessel: string; steuerschluessel: Record<string, string> }[] = (await api(page.request, 'queries', 'category.list', { date: tag, direction: richtung }, h)).body.entries
  const kat = k.find((x) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))!
  const satz = Object.keys(kat.steuerschluessel).find((s) => Number(s) === 19)!
  const e = await einliefern(page.request, mandant, [pdf()], 'application/pdf')
  const r = await api(page.request, 'commands', 'buchung.record', {
    beleg_id: e.beleg_id,
    case_id: e.case_id,
    belegdaten: { belegart: 'rechnung', aussteller: richtung === 'einnahme' ? 'Steuer Muster GmbH' : 'Lieferant Muster KG', belegdatum: tag, leistungsdatum: tag, rechnung_erhalten_am: richtung === 'ausgabe' ? tag : undefined, rows: [{ category: kat.schluessel, steuersatz: satz, netto }] },
    paid: 'bank',
  }, h)
  ok(r)
  return r.body
}

/** A GmbH with monthly Voranmeldung from December 2026, Steuernummer, one sale and one expense. */
async function steuerMandant(page: Page, organkreis?: 'nein') {
  const { mandant } = await konto(page, { mandant: 'Steuer Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-12-01', voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'master_data.set', { steuernummer: '12/345/67890', finanzamt: 'Finanzamt Musterstadt' }, h)) // synthetic, leakguard: allow
  await buchen(page, mandant!, 'einnahme', '1000.00', '2026-12-10')
  await buchen(page, mandant!, 'ausgabe', '200.00', '2026-12-12')
  if (organkreis) ok(await api(page.request, 'commands', 'organkreis.answer', { answer: organkreis }, h))
  return { mandant: mandant!, h }
}

/** Freigabe and Transferticket through the API, as an earlier session would have done. */
async function uebermitteln(page: Page, h: H, ticket: string) {
  const m = (await api(page.request, 'queries', 'filing.get', { meldung: M }, h)).body
  await faktorAn(page.request)
  ok(await api(page.request, 'commands', 'filing.release', { meldung: M, hash: m.stand_hash, werte: m.stand.werte, checked: true }, h))
  ok(await api(page.request, 'commands', 'filing.transmit', { meldung: M, weg: 'von_hand' }, h))
  ok(await api(page.request, 'commands', 'filing.mark_as_transmitted', { meldung: M, transferticket: ticket }, h))
}

const FREIGEGEBEN = 'freigegeben, noch nicht übermittelt'

test('Ganzer Weg: Meldung, Kennzahl bis Beleg und zurück, Freigabe, Eingabeblatt in Formularreihenfolge, Transferticket; vorher überall "freigegeben, noch nicht übermittelt"', async ({ page, isMobile }) => {
  await steuerMandant(page)
  await page.goto(`/#/steuern/${M}`)
  await expect(page.getByRole('heading', { level: 1 })).toContainText('Dezember 2026')

  // The Rückfrage stands above everything and blocks the Freigabe until answered.
  await expect(page.getByText('Gehört das Unternehmen zu einem Organkreis?')).toBeVisible()
  await expect(page.getByText('Voranmeldungszeitraum: Monat')).toBeVisible()
  await a11y(page)
  await page.getByRole('button', { name: 'Nein', exact: true }).click()
  await expect(page.getByText('Gehört das Unternehmen zu einem Organkreis?')).toHaveCount(0)
  await expect(page.getByTestId('ergebnis')).toHaveText('152,00 €')
  await keinZertifikat(page)

  // drill-down: Kennzahl 81, its Buchung, the Beleg, and back
  const zeile = page.getByRole('row').filter({ hasText: 'Kz 81' })
  await zeile.getByRole('link', { name: '1 Buchung' }).click()
  await page.locator('a[href*="/buchung/"]').first().click()
  const buchung = page.getByRole('dialog')
  await expect(buchung).toContainText('Buchung')
  await a11y(page)
  await buchung.getByRole('link', { name: /^Beleg / }).click()
  await expect(page).toHaveURL(/#\/belege\/alle\//)
  await page.goBack()
  await page.goBack()
  await expect(page).toHaveURL(new RegExp(`#/steuern/${M}\\?kz=`))
  if (!isMobile) await keinQuerscrollen(page)

  // the Freigabe: the button names the one thing missing
  await page.getByRole('link', { name: 'Prüfen und freigeben' }).last().click()
  await expect(page).toHaveURL(new RegExp(`#/steuern/${M}/freigabe$`))
  const knopf = page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' })
  await expect(knopf).toBeDisabled()
  await expect(page.getByTestId('fehlt')).toHaveText('Bestätige erst, dass du die Werte geprüft hast.')
  await expect(page.getByTestId('hash')).toContainText('Prüfsumme')
  await expect(page.getByText('Von Hand in Mein ELSTER')).toBeVisible()
  await a11y(page)
  await keinZertifikat(page)
  const check = page.getByLabel('Ich habe die Werte geprüft. Sie sind richtig und vollständig.')
  if (isMobile) {
    // checkbox and button in thumb reach without scrolling, no sideways scrolling
    await keinQuerscrollen(page)
    for (const el of [check, knopf]) {
      const b = (await el.boundingBox())!
      expect(b.y + b.height).toBeLessThanOrEqual(844)
      expect(b.y).toBeGreaterThanOrEqual(0)
    }
  }
  await check.check()
  await expect(knopf).toBeEnabled()
  await knopf.click()

  // the step-up: without a second factor the Freigabe sets it up here and then goes on (ADR 0036)
  const stepup = page.getByRole('dialog', { name: 'Erst den zweiten Faktor einrichten' })
  await expect(stepup).toBeVisible()
  await stepup.locator('#faktor-pw').fill(PASSWORT)
  await stepup.getByRole('button', { name: 'Weiter' }).click()
  const geheimnis = (await stepup.getByTestId('totp-geheimnis').innerText()).trim()
  await stepup.getByLabel('Code', { exact: true }).fill(totp(geheimnis, Date.parse(UHR)))
  await stepup.getByRole('button', { name: 'Bestätigen' }).click()
  await stepup.getByLabel('Ich habe die Codes gesichert').check()
  await a11y(page)
  await stepup.getByRole('button', { name: 'Weiter' }).click()
  await expect(stepup).toBeHidden()

  // the input sheet in the line order of the form, "Kopieren" per value
  const blatt = page.getByTestId('eingabeblatt')
  await expect(blatt).toBeVisible()
  const kz = await blatt.locator('.kz').allInnerTexts()
  expect(kz.filter((x) => x.startsWith('Kz'))).toEqual(['Kz 81', 'Kz 66', 'Kz 83'])
  await expect(blatt.getByRole('button', { name: 'Kz 81 kopieren' })).toBeVisible()
  await expect(blatt.getByRole('listitem').filter({ hasText: 'Kz 81' })).toContainText('1000')
  await expect(blatt.getByRole('listitem').filter({ hasText: 'Zeile 48' })).toContainText('Kontrollwert')
  if (isMobile) await keinQuerscrollen(page)
  await expect(page.getByText(/Noch nicht übermittelt/)).toBeVisible()
  await a11y(page)
  await keinZertifikat(page)

  // "freigegeben, noch nicht übermittelt" on the Meldung, in the list, in the Fristen, on the Startseite
  await page.goto(`/#/steuern/${M}`)
  await expect(page.getByTestId('zustand')).toHaveText(FREIGEGEBEN)
  await page.goto('/#/steuern/meldungen')
  await expect(page.getByTestId(`zeile-${M}`)).toContainText(FREIGEGEBEN)
  await a11y(page)
  await page.goto('/#/steuern/fristen')
  await expect(page.getByTestId(`frist-${M}`)).toContainText(FREIGEGEBEN)
  await a11y(page)
  await page.goto('/#/startseite')
  await expect(page.getByTestId('start-frist').filter({ hasText: 'Dezember 2026' })).toContainText(FREIGEGEBEN)

  // the Transferticket: übermittelt everywhere, the Startseite no longer names it
  await page.goto(`/#/steuern/${M}/freigabe`)
  await page.getByLabel('Transferticket').fill('  et-muster-0001  ')
  await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
  await expect(page.getByRole('heading', { name: 'Übermittelt. Deine Meldung ist vermerkt.' })).toBeVisible()
  await expect(page.getByTestId('transferticket')).toHaveText('et-muster-0001')
  await a11y(page)
  await page.goto('/#/steuern/meldungen')
  await expect(page.getByTestId(`zeile-${M}`)).toContainText('übermittelt')
  await expect(page.getByTestId(`zeile-${M}`)).not.toContainText(FREIGEGEBEN)
  await page.goto('/#/steuern/fristen')
  await expect(page.getByTestId(`frist-${M}`)).toContainText('erledigt')
  await page.goto('/#/startseite')
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible()
  await expect(page.locator('main')).not.toContainText('Dezember 2026')
})

test('Startseite: Überfälliges zuerst (mehrere als eine Zeile, nie "in Arbeit"), dann die nächste fällige Frist', async ({ page }) => {
  ok(await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' })) // synthetic seed password, leakguard: allow
  await page.goto('/#/startseite')
  const zeilen = page.getByTestId('start-frist')
  // attention.list takes about 4.5 s on this seed (two year-end workbooks, train29 measurement); under
  // load more than the default 5 s
  await expect(zeilen.first()).toContainText(/überfällige Fristen/, { timeout: 20_000 })
  await expect(zeilen.first().getByTestId('start-frist-stand')).toHaveText('überfällig')
  await expect(zeilen.nth(1).getByTestId('start-frist-stand')).not.toHaveText('überfällig')
})

test('Berichtigung: nach einer Buchung im übermittelten Zeitraum zeigt die Meldung beide Werte, das Eingabeblatt der Berichtigung trägt "Berichtigte Anmeldung"', async ({ page }) => {
  const { mandant, h } = await steuerMandant(page, 'nein')
  await uebermitteln(page, h, 'et-muster-0002')
  // The warning of the Buchung itself (period_already_filed): filing.rs.
  await buchen(page, mandant, 'einnahme', '500.00', '2026-12-20')

  await page.goto(`/#/steuern/${M}`)
  await expect(page.getByTestId('zustand')).toHaveText('Berichtigung nötig')
  const vergleich = page.getByRole('table', { name: 'Übermittelt und neu berechnet' })
  await expect(vergleich).toContainText('152,00 €')
  await expect(vergleich).toContainText('247,00 €')
  await expect(page.getByText(/unverzüglich/)).toBeVisible()
  await a11y(page)
  await keinZertifikat(page)

  await page.getByRole('link', { name: 'Berichtigung prüfen und freigeben' }).last().click()
  await expect(page.getByRole('heading', { name: 'Berichtigung prüfen und freigeben' })).toBeVisible()
  await page.getByLabel('Ich habe die Werte geprüft. Sie sind richtig und vollständig.').check()
  await page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' }).click()
  await expect(page.getByTestId('eingabeblatt').getByRole('listitem').filter({ hasText: 'Kz 10' })).toContainText('1')

  // the first version stays readable with its Transferticket
  await page.goto(`/#/steuern/${M}`)
  await expect(page.getByText(/Version 1, von Hand in Mein ELSTER, .*Transferticket et-muster-0002/)).toBeVisible()
})

// The period locked and a second transmission refused: filing.rs.
test('Extern abgegeben: andere Werte, die Abweichung steht je Kennzahl', async ({ page, isMobile }) => {
  await steuerMandant(page, 'nein')
  await page.goto(`/#/steuern/${M}`)
  await page.getByRole('link', { name: 'Schon woanders abgegeben?' }).click()
  const sheet = page.getByRole('dialog', { name: 'Extern abgegebene Meldung erfassen' })
  await expect(sheet.getByLabel('Voranmeldungszeitraum')).toHaveValue(M)
  await a11y(page)
  await sheet.getByLabel('Kz 81').fill('900')
  await sheet.getByLabel('Kz 83').fill('133,00')
  await sheet.getByLabel('Transferticket').fill('et-extern-0003')
  await sheet.getByLabel('Abgegeben am').fill('2027-01-04')
  if (isMobile) await keinQuerscrollen(page)
  await sheet.getByRole('button', { name: 'Speichern' }).click()

  await expect(page).toHaveURL(new RegExp(`#/steuern/${M}$`))
  await expect(page.getByText(/Extern abgegeben am .*et-extern-0003/)).toBeVisible()
  const vergleich = page.getByRole('table', { name: 'Übermittelt und neu berechnet' })
  await expect(vergleich.getByRole('row').filter({ hasText: 'Kz 81' })).toContainText('900')
  await expect(vergleich.getByRole('row').filter({ hasText: 'Kz 81' })).toContainText('1.000')
  await a11y(page)
  await keinZertifikat(page)
})

test('Organkreis: Ja lässt die Meldung ohne Freigabe und "entfällt" in Liste und Fristen; Nein wird nur einmal gefragt', async ({ page }) => {
  await steuerMandant(page)
  await page.goto(`/#/steuern/${M}`)
  await page.getByRole('button', { name: 'Ja', exact: true }).click()
  await page.getByLabel('Gehört zum Organkreis seit').fill('2020-01-01')
  await page.getByRole('button', { name: 'Ja, speichern' }).click()
  await expect(page.getByText('Als Organgesellschaft gibt dieses Unternehmen keine Voranmeldung ab')).toBeVisible()
  await expect(page.getByTestId('ergebnis')).toHaveText('152,00 €')
  await expect(page.getByRole('link', { name: 'Prüfen und freigeben' })).toHaveCount(0)
  await a11y(page)
  await page.goto(`/#/steuern/${M}/freigabe`)
  await expect(page.getByRole('heading', { name: 'Entfällt für dieses Unternehmen' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' })).toHaveCount(0)
  await page.goto('/#/steuern/meldungen')
  await expect(page.getByTestId(`zeile-${M}`)).toContainText('entfällt')
  await page.goto('/#/steuern/fristen')
  await expect(page.getByTestId(`frist-${M}`)).toContainText('entfällt')
  await keinZertifikat(page)

  // "Antwort ändern" reopens the question; "Nein" is recorded and never asked again
  await page.goto(`/#/steuern/${M}`)
  await page.getByRole('button', { name: 'Antwort ändern' }).click()
  await page.getByRole('button', { name: 'Nein', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('Notiert: kein Organkreis.')
  await page.reload()
  await expect(page.getByTestId('ergebnis')).toBeVisible()
  await expect(page.getByText('Gehört das Unternehmen zu einem Organkreis?')).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Prüfen und freigeben' }).last()).toBeVisible()
})

test('Einstellungen als Sätze: Land des Finanzamts und Dauerfristverlängerung ändern die Frist und ihre Markierung', async ({ page }) => {
  await steuerMandant(page, 'nein')
  await page.goto('/#/steuern/fristen')
  const frist = page.getByTestId(`frist-${M}`)
  await expect(frist).not.toContainText('Feiertagsprüfung')

  await page.goto('/#/steuern/einstellungen')
  await expect(page.getByText('Umsatzsteuerpflichtig, Voranmeldung jeden Monat')).toBeVisible()
  await expect(page.getByText('Finanzamt Musterstadt, Steuernummer 12/345/67890')).toBeVisible() // synthetic, leakguard: allow
  await expect(page.getByText('Über Mein ELSTER: von Hand')).toBeVisible()
  await a11y(page)
  await keinZertifikat(page)
  await page.getByLabel('Land des Finanzamts').selectOption('NW')
  await expect(page.locator('.toast')).toContainText('Gespeichert.')
  // The Dauerfristverlängerung comes from its Antrag (a Meldung), here one filed elsewhere (#134).
  await page.getByRole('link', { name: 'Antrag stellen' }).click()
  await page.getByLabel('Jahr', { exact: true }).selectOption('2026')
  await expect(page.getByRole('heading', { name: 'Antrag auf Dauerfristverlängerung 2026' })).toBeVisible()
  await page.getByRole('button', { name: 'Schon anderswo gestellt' }).click()
  await page.getByLabel('übermittelt am').fill('2026-02-10')
  await page.getByLabel('Transferticket').fill('et-dfv-2026')
  await page.getByLabel('Sondervorauszahlung (Kennzahl 38)').fill('0')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByText('Übermittelt. Die Dauerfristverlängerung gilt.')).toBeVisible()
  await page.goto('/#/steuern/einstellungen')
  await expect(page.getByTestId('dfv')).toHaveText('Ja, seit 2026')

  await page.goto('/#/steuern/fristen')
  await expect(frist).not.toContainText('Feiertagsprüfung')
  await expect(frist).toContainText('mit Dauerfristverlängerung')
})

// The app's today is the instance's (ctx.today), never the browser's: with the browser in another
// year the year-end opens at the year before the instance's day (UI check train 12).
test('Heute kommt von der Instanz, nicht vom Browser @desktop', async ({ page }) => {
  await page.clock.setFixedTime(new Date('2025-06-01T10:00:00Z'))
  ok(await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' })) // synthetic seed password, leakguard: allow
  await page.goto('/#/steuern/jahresabschluss')
  await expect(page).toHaveURL(/#\/steuern\/jahresabschluss\/2026$/)
  await expect(page.getByRole('heading', { level: 1 })).toContainText('2026')
})
