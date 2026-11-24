// Work 1b (#137): the Rücknahme of a Regel from its detail view, and the row Sammelkorrektur of
// the Freigaberichtlinie, at 390 px and 1280 px.
import { test, expect, a11y, keinQuerscrollen, konto, api, lesung, einliefern, png, faktorAn } from './hilfe'

const heute = () => new Date().toLocaleDateString('sv-SE')

test('Rücknahme: pausieren, Vorschau mit Begründung, eine Bestätigung, danach Regel erneut anwenden', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Regel Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const k: { schluessel: string; steuerschluessel: Record<string, string> }[] = (await api(page.request, 'queries', 'kategorie.liste', { datum: heute(), richtung: 'ausgabe' }, h)).body.eintraege
  const kat = k.find((x) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))!
  const satz = Object.keys(kat.steuerschluessel).find((s) => Number(s) === 19)!
  const beleg = async (n: string, brutto: string) => {
    const bild = png()
    await lesung(page.request, bild, {
      belegart: { wert: 'rechnung', zustand: 'gelesen' },
      aussteller: { wert: 'Energie Muster AG', zustand: 'gelesen' },
      belegdatum: { wert: heute(), zustand: 'gelesen' },
      leistungsdatum: { wert: heute(), zustand: 'gelesen' },
      rechnungsnummer: { wert: n, zustand: 'gelesen' },
      brutto: { wert: brutto, zustand: 'gelesen' },
    })
    return einliefern(page.request, mandant!, [bild])
  }
  const e0 = await beleg('K-0', '119.00')
  const b0 = await api(page.request, 'commands', 'buchung.erfassen', { beleg_id: e0.beleg_id, vorgang_id: e0.vorgang_id, bezahlt: 'bank',
    belegdaten: { aussteller: 'Energie Muster AG', belegdatum: heute(), leistungsdatum: heute(), rechnungsnummer: 'K-0', brutto: '119.00', zeilen: [{ kategorie: kat.schluessel, steuersatz: satz, brutto: '119.00' }] } }, h)
  expect(b0.status, JSON.stringify(b0.body)).toBe(200)
  const entwurf = await api(page.request, 'queries', 'regel.entwurf_aus_vorgang', { vorgang_id: e0.vorgang_id }, h)
  const regel = (await api(page.request, 'commands', 'regel.anlegen', { regel: entwurf.body.regel }, h)).body
  expect((await api(page.request, 'commands', 'regel.aktivieren', { regel_id: regel.regel_id }, h)).status).toBe(200)
  const neue = [await beleg('K-1', '100.00'), await beleg('K-2', '130.00')]
  for (const e of neue)
    await expect.poll(async () => (await api(page.request, 'queries', 'vorgang.lesen', { vorgang_id: e.vorgang_id }, h)).body.zustand, { timeout: 15_000 }).toBe('gebucht')

  await page.goto(`/#/konto/automatisierung/regeln/${regel.regel_id}`)
  await expect(page.getByRole('heading', { name: regel.name })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Alles zurücknehmen, was diese Regel gebucht hat' })).toHaveCount(0)
  const regelSheet = page.getByRole('dialog', { name: regel.name })
  await regelSheet.getByRole('switch').uncheck()
  await page.getByRole('link', { name: 'Alles zurücknehmen, was diese Regel gebucht hat' }).click()
  const sheet = page.getByRole('dialog', { name: 'Alles zurücknehmen, was diese Regel gebucht hat' })
  await expect(sheet).toContainText('2 Buchungen werden storniert')
  await expect(sheet).toContainText('Das kann nicht zurückgenommen werden. Die Vorgänge kommen in den Eingang zurück.')
  await expect(sheet).toContainText('Wird nur aufgelistet')
  const los = sheet.getByRole('button', { name: '2 Buchungen zurücknehmen' })
  await expect(los).toBeDisabled()
  await sheet.getByLabel('Begründung').fill('Die Regel hat auf die falsche Kategorie gebucht.')
  await a11y(page)
  await keinQuerscrollen(page)
  await los.click()
  await expect(sheet).toHaveCount(0)
  await expect(page.getByText(/zurückgenommen: 2 Buchungen/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Regel erneut anwenden' })).toBeDisabled()
  await expect(page.getByText('Von dieser Regel gibt es nichts, was sich zurücknehmen lässt.')).toBeVisible()
  await a11y(page)
  for (const e of neue) expect((await api(page.request, 'queries', 'vorgang.lesen', { vorgang_id: e.vorgang_id }, h)).body.zustand).not.toBe('gebucht')

  // Switched on again, the Regel books the returned Vorgänge again.
  await regelSheet.getByRole('switch').check()
  await page.getByRole('button', { name: 'Regel erneut anwenden' }).click()
  await expect(page.getByText('2 Vorgänge erneut gebucht.')).toBeVisible()
})

test('Freigaberichtlinie: die Zeile Sammelkorrektur, die Zelle Regel ist fest auf nie', async ({ page }) => {
  await konto(page, { mandant: 'Richtlinie Muster GmbH' })
  await page.goto('/#/konto/automatisierung/freigaberichtlinie')
  const zeile = page.getByRole('row', { name: /Sammelkorrektur/ })
  await expect(zeile).toContainText('nie')
  await expect(zeile.getByRole('combobox')).toHaveCount(3)
  await expect(zeile.getByRole('combobox', { name: 'Sammelkorrektur, API-Schlüssel' })).toHaveValue('fragt_nach')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Rücknahme mit übermitteltem Zeitraum: nichts vorgewählt, einbezogen mit Folge, danach berichtigte Voranmeldung', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Zeitraum Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  const tag = heute()
  const meldung = `ustva-${tag.slice(0, 7)}`
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: `${tag.slice(0, 4)}-01-01`, voranmeldungszeitraum: 'monat', besteuerungsart: 'soll', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'stammdaten.setzen', { steuernummer: '12/345/67890', finanzamt: 'Finanzamt Musterstadt' }, h)) // synthetic, leakguard: allow
  ok(await api(page.request, 'commands', 'organkreis.beantworten', { antwort: 'nein' }, h))
  await faktorAn(page.request)
  const k: { schluessel: string; steuerschluessel: Record<string, string> }[] = (await api(page.request, 'queries', 'kategorie.liste', { datum: tag, richtung: 'ausgabe' }, h)).body.eintraege
  const kat = k.find((x) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))!
  const satz = Object.keys(kat.steuerschluessel).find((s) => Number(s) === 19)!
  const beleg = async (n: string, brutto: string) => {
    const bild = png()
    await lesung(page.request, bild, {
      belegart: { wert: 'rechnung', zustand: 'gelesen' },
      aussteller: { wert: 'Energie Muster AG', zustand: 'gelesen' },
      belegdatum: { wert: tag, zustand: 'gelesen' },
      leistungsdatum: { wert: tag, zustand: 'gelesen' },
      rechnungsnummer: { wert: n, zustand: 'gelesen' },
      brutto: { wert: brutto, zustand: 'gelesen' },
    })
    return einliefern(page.request, mandant!, [bild])
  }
  const e0 = await beleg('Z-0', '119.00')
  ok(await api(page.request, 'commands', 'buchung.erfassen', { beleg_id: e0.beleg_id, vorgang_id: e0.vorgang_id, bezahlt: 'bank',
    belegdaten: { aussteller: 'Energie Muster AG', belegdatum: tag, leistungsdatum: tag, rechnungsnummer: 'Z-0', brutto: '119.00', zeilen: [{ kategorie: kat.schluessel, steuersatz: satz, brutto: '119.00' }] } }, h))
  const entwurf = await api(page.request, 'queries', 'regel.entwurf_aus_vorgang', { vorgang_id: e0.vorgang_id }, h)
  const regel = (await api(page.request, 'commands', 'regel.anlegen', { regel: entwurf.body.regel }, h)).body
  ok(await api(page.request, 'commands', 'regel.aktivieren', { regel_id: regel.regel_id }, h))
  const e1 = await beleg('Z-1', '130.00')
  await expect.poll(async () => (await api(page.request, 'queries', 'vorgang.lesen', { vorgang_id: e1.vorgang_id }, h)).body.zustand, { timeout: 15_000 }).toBe('gebucht')
  ok(await api(page.request, 'commands', 'regel.pausieren', { regel_id: regel.regel_id }, h))
  // The period is transmitted with the values as computed.
  const vorher = (await api(page.request, 'queries', 'meldung.lesen', { meldung }, h)).body
  const werte = Object.fromEntries(Object.entries(vorher.stand.werte as Record<string, string>).filter(([kz]) => /^\d+$/.test(kz) && kz !== '10'))
  ok(await api(page.request, 'commands', 'meldung.extern_erfassen', { meldung, uebermittelt_am: tag, transferticket: 'et-ruecknahme-1', werte }, h))

  await page.goto(`/#/konto/automatisierung/regeln/${regel.regel_id}/ruecknahme`)
  const sheet = page.getByRole('dialog', { name: 'Alles zurücknehmen, was diese Regel gebucht hat' })
  await expect(sheet).toContainText('0 Buchungen werden storniert')
  const ein = sheet.getByRole('checkbox', { name: 'Einbeziehen' })
  await expect(ein).not.toBeChecked()
  const monat = new Date(`${tag}T12:00:00`).toLocaleDateString('de-DE', { month: 'long', year: 'numeric' })
  await expect(sheet).not.toContainText('Führt zu einer berichtigten Voranmeldung')
  await ein.check()
  await expect(sheet).toContainText(`Führt zu einer berichtigten Voranmeldung für ${monat}.`)
  await expect(sheet).toContainText('1 Buchung wird storniert')
  await sheet.getByLabel('Begründung').fill('Die Regel hat auf die falsche Kategorie gebucht.')
  await a11y(page)
  await keinQuerscrollen(page)
  await sheet.getByRole('button', { name: '1 Buchung zurücknehmen' }).click()
  await expect(sheet).toHaveCount(0)
  expect((await api(page.request, 'queries', 'meldung.lesen', { meldung }, h)).body.zustand).toBe('berichtigung_noetig')
})
