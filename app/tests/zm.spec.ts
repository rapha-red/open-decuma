// Filing 2 in the browser: the Zusammenfassende Meldung of the fourth quarter 2026 following the
// prototype routes #/steuern/zm-2026-q4 and #/steuern/zm-2026-q4/freigabe: open, expand a line to
// its Buchungen, release, read the input sheet, enter the Transferticket; the list and the Fristen
// show it. The instance runs with its clock set to 5 January 2027, the browser with the same day.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, faktorAn } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-01-05T09:00:00Z'
const FR = 'FR12345678901' // leakguard: allow (format pattern of the kb)
const NL = 'NL123456789B01' // leakguard: allow (format pattern of the kb)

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

const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

/** A GmbH with USt-IdNr. and services to two Kunden in other member states in the fourth quarter. */
async function zmMandant(page: Page) {
  const { mandant } = await konto(page, { mandant: 'Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: '2026-10-01', voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'stammdaten.setzen', { steuernummer: 'Muster-Steuernummer', ust_idnr: `DE${'0'.repeat(9)}` }, h))
  ok(await api(page.request, 'commands', 'rechnungsangaben.setzen', { absender: { strasse: 'Musterstraße 1', plz: '12345', ort: 'Musterstadt', email: 'rechnung@example.com' } }, h))
  for (const [land, id, tag, netto] of [['FR', FR, '2026-10-15', '9100.00'], ['FR', FR, '2026-12-01', '3300.00'], ['NL', NL, '2026-11-05', '16600.00']]) {
    const k = await api(page.request, 'commands', 'geschaeftspartner.anlegen', { rollen: ['kunde'], name: `Kunde ${land} ${tag}`, strasse: 'Beispielweg 2', plz: '54321', ort: 'Beispielstadt', land, sitz: 'eu', kundenart: 'unternehmer', ust_idnr: id, email_rechnung: 'buchhaltung@example.com' }, h)
    ok(k)
    const e = await api(page.request, 'commands', 'rechnung.entwurf_anlegen', { kunde_id: k.body.geschaeftspartner_id, leistungsdatum: tag, positionen: [{ bezeichnung: 'Beratung', menge: '1', einheit: 'Stunde', preis_netto: netto, kategorie: 'erloes_eu_unternehmer' }] }, h)
    ok(e)
    ok(await api(page.request, 'commands', 'rechnung.ausstellen', { rechnung_id: e.body.rechnung_id }, h))
  }
  return h
}

test('Zusammenfassende Meldung: Zeile bis Buchung, Freigabe, Eingabeblatt je USt-IdNr., Transferticket; Liste und Fristen zeigen sie', async ({ page, isMobile }) => {
  await zmMandant(page)
  await page.goto('/#/steuern/zm-2026-q4')
  await expect(page.getByRole('heading', { level: 2 })).toHaveText('Zusammenfassende Meldung 4. Quartal 2026')
  await expect(page.getByTestId('summe')).toHaveText('29.000,00 €')
  await expect(page.getByTestId('frist')).toContainText('25. Jan. 2027')
  const fr = page.getByTestId(`zeile-${FR}:S`)
  await expect(fr).toContainText('12.400,00 €')
  await fr.getByRole('link', { name: '2 Buchungen' }).click()
  await expect(page.locator('tr.unter')).toHaveCount(2)
  await a11y(page)
  if (!isMobile) await keinQuerscrollen(page)

  await faktorAn(page.request)
  await page.getByRole('link', { name: 'Prüfen und freigeben' }).click()
  await expect(page).toHaveURL(/#\/steuern\/zm-2026-Q4\/freigabe$/)
  await expect(page.getByText('Von Hand in Mein ELSTER')).toBeVisible()
  await expect(page.getByText(/Datei/)).toHaveCount(0)
  await a11y(page)
  await page.getByLabel('Ich habe die Werte geprüft. Sie sind richtig und vollständig.').check()
  await page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' }).click()
  const blatt = page.getByTestId('eingabeblatt')
  await expect(blatt.getByRole('listitem')).toHaveCount(2)
  await expect(blatt.getByRole('listitem').filter({ hasText: NL })).toContainText('16600')
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)

  await page.getByLabel('Transferticket').fill('et-zm-0001')
  await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
  await expect(page.getByTestId('transferticket')).toHaveText('et-zm-0001')
  await page.goto('/#/steuern/meldungen')
  await expect(page.getByTestId('zeile-zm-2026-Q4')).toContainText('übermittelt')
  await a11y(page)
  await page.goto('/#/steuern/fristen')
  await expect(page.getByTestId('frist-zm-2026-Q4')).toContainText('übermittelt')
})
