// Books 3 in the browser, following the prototype routes of the section Einnahmen: the path by hand
// from Kunde and Produkt to a paid Rechnung, the upload of own Rechnungen with their number
// warnings, the CSV import, a rejected delivery, a series run by the clock, the Mahnungen through
// their levels, and an Angebot turned into a Rechnung. The instance of this file runs with its
// clock set and every test sets it again (and the browser's) before it starts, so no test depends
// on the wall clock or on another test. Every test runs at 390 px and at 1280 px.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, keinQuerscrollen, pdf, PASSWORT, kasse } from './hilfe'
import { starte } from './instanz'

const START = '2026-03-02T09:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', START])
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

type H = Record<string, string>
const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)

/** Instance and browser at one moment; the session is renewed, since it may have expired. The app
 *  is left first, so no request of the old page meets the moved clock; `ziel` opens afterwards. */
async function uhr(page: Page, email: string, zeit: string, ziel?: string) {
  await page.goto('about:blank')
  expect((await page.request.put('/dev/clock', { data: { time: zeit } })).status()).toBe(200)
  await page.clock.setFixedTime(new Date(zeit))
  ok(await api(page.request, 'commands', 'sitzung.anmelden', { email, passwort: PASSWORT }))
  if (ziel) await page.goto(ziel)
}

/** A GmbH with Steuernummer and sender address, ready to issue Rechnungen. */
async function mandant(page: Page) {
  await page.request.put('/dev/clock', { data: { time: START } })
  await page.clock.setFixedTime(new Date(START))
  const { email, mandant } = await konto(page, { mandant: 'Rechnung Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'stammdaten.setzen', { steuernummer: 'Muster-Steuernummer', ust_idnr: `DE${'0'.repeat(9)}` }, h))
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  ok(await api(page.request, 'commands', 'rechnungsangaben.setzen', { absender: { strasse: 'Musterstraße 1', plz: '12345', ort: 'Musterstadt', email: 'rechnung@example.com' } }, h))
  return { email, h }
}
const KUNDE = { rollen: ['kunde'], name: 'Beispiel AG', strasse: 'Beispielweg 2', plz: '54321', ort: 'Beispielstadt', kundenart: 'unternehmer', email_rechnung: 'buchhaltung@example.com' }
async function kunde(page: Page, h: H, extra: Record<string, unknown> = {}) {
  const r = await api(page.request, 'commands', 'geschaeftspartner.anlegen', { ...KUNDE, ...extra }, h)
  ok(r)
  return r.body.geschaeftspartner_id as string
}
async function produkt(page: Page, h: H, preis = '100.00') {
  const r = await api(page.request, 'commands', 'produkt.anlegen', { name: 'Beratung', einheit: 'Stunde', preis_netto: preis, kategorie: 'erloes_inland_19', steuersatz: '19' }, h)
  ok(r)
  return r.body.produkt_id as string
}
/** An issued Rechnung over 10 hours at 100 euros: 1,190.00 gross. */
async function rechnung(page: Page, h: H, k: string, p: string) {
  const e = await api(page.request, 'commands', 'rechnung.entwurf_anlegen', { kunde_id: k, leistungsdatum: '2026-03-02', positionen: [{ produkt_id: p, menge: '10' }] }, h)
  ok(e)
  const a = await api(page.request, 'commands', 'rechnung.ausstellen', { rechnung_id: e.body.rechnung_id }, h)
  ok(a)
  return a.body as { rechnung_id: string; posten_id: string; nummer: string }
}
const pruefen = async (page: Page, isMobile: boolean) => {
  await a11y(page)
  if (isMobile) await keinQuerscrollen(page)
}

test('Von Hand: Kunde und Produkt anlegen, Rechnung schreiben, ausstellen und senden; nach einer Zahlung von Hand ist sie bezahlt', async ({ page, isMobile }) => {
  const { h } = await mandant(page)
  await kasse(page.request, h)

  await page.goto('/#/einnahmen/kunden/neu')
  await expect(page.getByRole('navigation', { name: 'Einnahmen' }).getByRole('link', { name: 'Kunden' })).toHaveAttribute('aria-current', 'page')
  const gp = page.getByRole('dialog')
  await gp.getByLabel('Name', { exact: true }).fill('Beispiel AG')
  await gp.getByLabel('Straße').fill('Beispielweg 2')
  await gp.getByLabel('PLZ').fill('54321')
  await gp.getByLabel('Ort').fill('Beispielstadt')
  await gp.getByLabel('E-Mail für Rechnungen').fill('buchhaltung@example.com')
  await pruefen(page, isMobile)
  await gp.getByRole('button', { name: 'Speichern' }).click()
  await expect(page).toHaveURL(/#\/einnahmen\/kunden$/)
  await expect(page.getByRole('row').filter({ hasText: 'Beispiel AG' })).toBeVisible()

  await page.goto('/#/einnahmen/produkte/neu')
  const pr = page.getByRole('dialog')
  await pr.getByLabel('Produkt oder Leistung').fill('Beratung')
  await pr.getByLabel('Einheit').fill('Stunde')
  await pr.getByLabel('Nettopreis').fill('100,00')
  await pr.getByLabel('Kategorie').selectOption('erloes_inland_19')
  await pruefen(page, isMobile)
  await pr.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByRole('row').filter({ hasText: 'Beratung' })).toContainText('100,00 €')

  await page.goto('/#/einnahmen/rechnungen/neu')
  const ed = page.getByRole('dialog', { name: 'Rechnung schreiben' })
  await ed.getByLabel('Kunde', { exact: true }).selectOption({ label: 'Beispiel AG' })
  await ed.getByLabel('Position 1', { exact: true }).selectOption({ label: 'Beratung' })
  await ed.getByLabel('Menge der Position 1').fill('10')
  const seite = ed.getByTestId('seite')
  await expect(seite).toContainText('1.190,00 €')
  await expect(seite).toContainText('ENTWURF')
  await pruefen(page, isMobile)
  await ed.getByRole('button', { name: 'Ausstellen und senden' }).click()
  const frage = page.getByRole('dialog', { name: 'Rechnung ausstellen und senden?' })
  await expect(frage).toContainText('Die Rechnung bekommt jetzt ihre Nummer und lässt sich danach nicht mehr ändern, nur stornieren oder korrigieren.')
  await expect(frage).toContainText('buchhaltung@example.com')
  await frage.getByRole('button', { name: 'Ausstellen und senden' }).click()

  const re = page.getByRole('dialog', { name: 'RE-2026-0001' })
  await expect(re.getByTestId('zustand')).toHaveText('gesendet')
  await expect(re.getByTestId('seite')).toContainText('RE-2026-0001')
  await pruefen(page, isMobile)
  const post: { an: string; anhaenge?: { medientyp: string }[] }[] = await (await page.request.get('/dev/post')).json()
  expect(post.filter((m) => m.an === 'buchhaltung@example.com').at(-1)?.anhaenge?.map((a) => a.medientyp)).toEqual(['application/pdf'])
  const id = page.url().split('/').at(-1)!
  const r = (await api(page.request, 'queries', 'rechnung.lesen', { rechnung_id: id }, h)).body
  const journal = (await api(page.request, 'queries', 'journal.liste', {}, h)).body
  expect(JSON.stringify(journal.zeilen)).toContain(r.buchung_id)
  expect((await api(page.request, 'queries', 'offener_posten.lesen', { posten_id: r.posten_id }, h)).body.rest).toBe('1190.00')

  await re.getByRole('link', { name: 'Zahlung erfassen' }).click()
  const op = page.getByRole('dialog')
  await op.getByRole('button', { name: 'Zahlung erfassen' }).click()
  await op.getByLabel('Wie bezahlt?').selectOption('bar')
  await op.getByRole('button', { name: 'Zahlung buchen' }).click()
  await expect(op.getByTestId('rest')).toHaveText('0,00 €')
  await page.goto(`/#/einnahmen/rechnungen/${id}`)
  await expect(page.getByRole('dialog').getByTestId('zustand')).toHaveText('bezahlt')
})

test('Eigene Rechnung hochladen: sie behält ihre Nummer; eine doppelte Nummer und eine Lücke warnen, beide werden gespeichert', async ({ page, isMobile }) => {
  const { h } = await mandant(page)
  await kunde(page, h)
  // Different amounts: the same Rechnung twice would be a duplicate of the content, not of the number.
  const speichern = async (nummer: string, netto: string) => {
    await page.goto('/#/einnahmen/rechnungen/hochladen')
    const s = page.getByRole('dialog', { name: 'Rechnung hochladen' })
    await s.getByTestId('re-dokument').setInputFiles({ name: `${nummer}.pdf`, mimeType: 'application/pdf', buffer: pdf() })
    await expect(s.getByTestId('re-datei')).toContainText(`${nummer}.pdf`)
    await s.getByLabel('Kunde', { exact: true }).selectOption({ label: 'Beispiel AG' })
    await s.getByLabel('Nummer').fill(nummer)
    await s.getByLabel('Netto').fill(netto)
    await s.getByRole('button', { name: 'Speichern' }).click()
    return s
  }
  const hoch = async (nummer: string, netto: string, brutto: string) => {
    await speichern(nummer, netto)
    const re = page.getByRole('dialog', { name: nummer })
    await expect(re.getByTestId('brutto')).toHaveText(brutto)
    return re
  }
  const erste = await hoch('ALT-0001', '200,00', '238,00 €')
  await expect(erste.locator('.warnungen')).toHaveCount(0)
  await pruefen(page, isMobile)
  // The same number again is refused (§ 14 Abs. 4 Satz 1 Nr. 4 UStG); nothing is saved.
  const zweite = await speichern('ALT-0001', '300,00')
  await expect(zweite.locator('[data-code="conflict"]')).toContainText('schon vergeben')
  const dritte = await hoch('ALT-0004', '400,00', '476,00 €')
  const luecke = dritte.locator('[data-code="luecke_in_der_nummernfolge"]')
  await expect(luecke).toContainText('ALT-0002')
  await expect(luecke).toContainText('ALT-0003')
  expect((await api(page.request, 'queries', 'rechnung.liste', { text: 'ALT-' }, h)).body.gesamt).toBe(2)

  // A Stornorechnung asks why; issuing it closes the Offener Posten, both keep their numbers.
  const original = page.url().split('/').at(-1)!
  await dritte.getByRole('button', { name: 'Stornorechnung' }).click()
  const warum = page.getByRole('dialog', { name: 'Warum wird die Rechnung storniert?' })
  await warum.getByLabel('Die Rechnung wird unverändert neu ausgestellt').check()
  await pruefen(page, isMobile)
  await warum.getByRole('button', { name: 'Stornorechnung' }).click()
  const storno = page.getByRole('dialog', { name: 'Stornorechnung' })
  await expect(storno.getByTestId('seite')).toContainText('-476,00 €')
  await storno.getByRole('button', { name: 'Nur ausstellen' }).click()
  await page.getByRole('dialog', { name: 'Rechnung ausstellen?' }).getByRole('button', { name: 'Nur ausstellen' }).click()
  await expect(page.getByRole('dialog').getByTestId('zustand')).toHaveText('ausgestellt')
  const o = (await api(page.request, 'queries', 'rechnung.lesen', { rechnung_id: original }, h)).body
  expect([o.zustand, o.nummer, Number(o.offen)]).toEqual(['storniert', 'ALT-0004', 0])
})

test('CSV-Import: die Vorschau zeigt "neu" und "schon vorhanden", Vorhandenes bleibt unverändert, dieselbe Datei über die API ergibt dasselbe', async ({ page, isMobile }) => {
  const { h } = await mandant(page)
  const alt = await kunde(page, h)
  const datei = Buffer.from('Firma;Ort;E-Mail\nBeispiel AG;Anderswo;anders@example.com\nNeukunde GmbH;Musterstadt;neu@example.com\n')
  const ueberApi = await api(page.request, 'commands', 'geschaeftspartner.importieren', { inhalt: datei.toString('base64'), rolle: 'kunde', kundenart: 'unternehmer', vorschau: true }, { ...h, 'Accept-Language': 'de' })
  ok(ueberApi)

  await page.goto('/#/einnahmen/kunden/import')
  const s = page.getByRole('dialog', { name: 'Kunden importieren' })
  await s.getByTestId('csv').setInputFiles({ name: 'kunden.csv', mimeType: 'text/csv', buffer: datei })
  await s.getByLabel('Kunden ohne Angabe in der Datei sind').selectOption('unternehmer')
  await expect(s.getByRole('row').filter({ hasText: 'Neukunde GmbH' })).toContainText('neu')
  await expect(s.getByRole('row').filter({ hasText: 'Beispiel AG' })).toContainText('schon vorhanden')
  await expect(s.getByTestId('imp-ergebnis')).toHaveText(ueberApi.body.ergebnis)
  await expect(s.getByLabel('Feld für die Spalte Firma')).toHaveValue('name')
  await pruefen(page, isMobile)
  await s.getByRole('button', { name: '1 übernehmen' }).click()
  await expect(page).toHaveURL(/#\/einnahmen\/kunden$/)
  await expect(page.getByRole('row').filter({ hasText: 'Neukunde GmbH' })).toBeVisible()
  const k = (await api(page.request, 'queries', 'geschaeftspartner.lesen', { geschaeftspartner_id: alt }, h)).body
  expect([k.ort, k.email_rechnung]).toEqual(['Beispielstadt', 'buchhaltung@example.com'])
})

test('Eine Rechnung, deren Zustellung zurückgewiesen wird, ist "nicht zugestellt" und wird auch nach der Fälligkeit nicht überfällig', async ({ page, isMobile }) => {
  const { email, h } = await mandant(page)
  const k = await kunde(page, h, { email_rechnung: 'abgewiesen@example.com' })
  const r = await rechnung(page, h, k, await produkt(page, h))
  expect((await page.request.put('/dev/post/abweisen', { data: { an: 'abgewiesen@example.com' } })).status()).toBe(200)

  await page.goto(`/#/einnahmen/rechnungen/${r.rechnung_id}`)
  const re = page.getByRole('dialog', { name: r.nummer })
  await expect(re.getByTestId('zustand')).toHaveText('ausgestellt')
  await re.getByRole('button', { name: 'Senden', exact: true }).click()
  const frage = page.getByRole('dialog', { name: 'Rechnung senden?' })
  await expect(frage).toContainText('abgewiesen@example.com')
  await frage.getByRole('button', { name: 'Senden' }).click()
  await expect(re.getByTestId('zustand')).toHaveText('nicht zugestellt')
  await expect(re.getByTestId('zustellung')).toContainText('zurückgewiesen')
  await pruefen(page, isMobile)

  await uhr(page, email, '2026-04-20T09:00:00Z', `/#/einnahmen/rechnungen/${r.rechnung_id}`)
  await expect(page.getByRole('dialog', { name: r.nummer }).getByTestId('zustand')).toHaveText('nicht zugestellt')
  await page.goto('/#/einnahmen/mahnungen')
  await expect(page.getByRole('row').filter({ hasText: r.nummer })).toHaveCount(0)
})

test('Wiederkehrend: drei Intervalle ergeben drei Entwürfe, ein neuer Preis gilt ab dem nächsten Lauf, eine pausierte Serie legt keinen an', async ({ page, isMobile }) => {
  const { email, h } = await mandant(page)
  await kunde(page, h)
  const p = await produkt(page, h, '50.00')
  const entwuerfe = async () => (await api(page.request, 'queries', 'rechnung.liste', { filter: { zustand: ['entwurf'] }, pro_seite: 50 }, h)).body

  await page.goto('/#/einnahmen/wiederkehrend/neu')
  const s = page.getByRole('dialog', { name: 'Wiederkehrende Rechnung' })
  await s.getByLabel('Kunde', { exact: true }).selectOption({ label: 'Beispiel AG' })
  await s.getByLabel('Position 1', { exact: true }).selectOption({ index: 1 })
  await s.getByRole('button', { name: 'monatlich' }).click()
  await s.getByLabel('Erster Lauf').fill('2026-03-02')
  await pruefen(page, isMobile)
  await s.getByRole('button', { name: 'Anlegen' }).click()
  const serie = page.getByRole('dialog', { name: 'Beispiel AG' })
  await expect(serie.getByTestId('naechster-lauf')).toContainText('59,50 €')
  await expect(serie.getByTestId('naechster-lauf')).toContainText('2. Apr. 2026')
  await expect(serie.getByTestId('naechster-lauf')).toContainText('2. Mai 2026')
  await pruefen(page, isMobile)

  ok({ status: (await page.request.post('/dev/takt')).status(), body: null })
  await page.goto(`/#/einnahmen/produkte/${p}`)
  await page.getByRole('dialog').getByLabel('Nettopreis').fill('60,00')
  await page.getByRole('dialog').getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByRole('row').filter({ hasText: 'Beratung' })).toContainText('60,00 €')
  await uhr(page, email, '2026-05-02T09:00:00Z')
  await page.request.post('/dev/takt')
  const e = await entwuerfe()
  expect(e.gesamt).toBe(3)
  expect(e.zeilen.map((z: { netto: string }) => z.netto).sort()).toEqual(['50.00', '60.00', '60.00'])

  await page.goto('/#/einnahmen/wiederkehrend')
  await page.getByRole('row').filter({ hasText: 'Beispiel AG' }).getByRole('button', { name: 'Pausieren' }).click()
  await expect(page.getByRole('row').filter({ hasText: 'Beispiel AG' })).toContainText('pausiert')
  await uhr(page, email, '2026-07-02T09:00:00Z')
  await page.request.post('/dev/takt')
  expect((await entwuerfe()).gesamt).toBe(3)
})

test('Mahnungen: eine Rechnung geht durch die Stufen; eine Teilzahlung senkt die nächste, Aussetzen braucht einen Grund, ein passender Bankumsatz hält die Mahnung an', async ({ page, isMobile }) => {
  const { email, h } = await mandant(page)
  await kasse(page.request, h)
  const r = await rechnung(page, h, await kunde(page, h), await produkt(page, h))
  ok(await api(page.request, 'commands', 'rechnung.senden', { rechnung_id: r.rechnung_id }, h))

  await page.goto('/#/einnahmen/mahnungen/einstellungen')
  const st = page.getByRole('dialog', { name: 'Einstellungen' })
  await st.getByRole('button', { name: '2', exact: true }).click()
  const zwei = st.getByRole('group', { name: 'Stufe 2' })
  await st.getByRole('group', { name: 'Stufe 1' }).getByLabel('Tage nach Fälligkeit').fill('7')
  await zwei.getByLabel('Tage nach Fälligkeit').fill('21')
  await zwei.getByLabel('Mahngebühr (optional)').fill('5,00')
  await zwei.getByLabel('Betreff').fill('Mahnung {nummer}')
  await pruefen(page, isMobile)
  await st.getByRole('button', { name: 'Speichern' }).click()
  await expect(page).toHaveURL(/#\/einnahmen\/mahnungen$/)

  await uhr(page, email, '2026-03-24T09:00:00Z', '/#/einnahmen/mahnungen')
  await page.getByRole('row').filter({ hasText: r.nummer }).getByRole('link').click()
  const fall = page.getByRole('dialog', { name: `Mahnfall ${r.nummer}` })
  await fall.getByRole('button', { name: 'Mahnung Stufe 1 erstellen' }).click()
  await expect(fall.locator('[data-code="bankdaten_alt"]')).toBeVisible()
  await expect(fall.getByTestId('mahnung-vorschau')).toContainText('1.190,00 €')
  await pruefen(page, isMobile)
  await fall.getByRole('button', { name: 'Per E-Mail senden' }).click()
  await page.getByRole('dialog', { name: 'Mahnung Stufe 1 senden?' }).getByRole('button', { name: 'Per E-Mail senden' }).click()
  const alt = page.getByRole('dialog', { name: 'Bankdaten älter als die Fälligkeit' })
  await expect(alt.getByTestId('bankdaten-alt')).toContainText('fällig')
  await alt.getByRole('button', { name: 'Trotzdem senden' }).click()
  await expect(fall.getByTestId('verlauf')).toContainText('Stufe 1 · gesendet')

  ok(await api(page.request, 'commands', 'zahlung.erfassen', { posten: [{ posten_id: r.posten_id, betrag: '190.00' }], datum: '2026-03-24', weg: 'bar' }, h))
  await page.reload()
  await fall.getByRole('button', { name: 'Aussetzen' }).click()
  await expect(fall.getByRole('alert')).toHaveAttribute('data-code', 'validation')

  const konto = await api(page.request, 'commands', 'bankkonto.anlegen', { name: 'Konto', iban: `DE00${'1'.padStart(18, '0')}`, anfangssaldo: '0.00', eroeffnet_am: '2026-01-01' }, h)
  ok(konto)
  ok(await api(page.request, 'commands', 'bankumsaetze.einliefern', {
    bankkonto_id: konto.body.bankkonto_id,
    anfangssaldo: { betrag: '0.00', datum: '2026-04-01' },
    endsaldo: { betrag: '1000.00', datum: '2026-04-01' },
    umsaetze: [{ buchungstag: '2026-04-01', betrag: '1000.00', name: 'Jemand', verwendungszweck: 'Zahlung' }],
  }, h))
  await uhr(page, email, '2026-04-07T09:00:00Z', `/#/einnahmen/mahnungen/${r.rechnung_id}`)
  await fall.getByRole('button', { name: 'Mahnung Stufe 2 erstellen' }).click()
  const halt = fall.getByRole('alert')
  await expect(halt).toHaveAttribute('data-code', 'conflict')
  await expect(halt.locator('.next')).toHaveText('Rückfrage zur Zahlung beantworten')
  const m = (await api(page.request, 'queries', 'mahnfall.lesen', { rechnung_id: r.rechnung_id }, h)).body
  ok(await api(page.request, 'commands', 'rueckfrage.beantworten', { rueckfrage_id: m.rueckfrage.rueckfrage_id, antwort: 'gehoert_nicht_dazu' }, h))

  await page.reload()
  await fall.getByRole('button', { name: 'Mahnung Stufe 2 erstellen' }).click()
  const vorschau = fall.getByTestId('mahnung-vorschau')
  await expect(vorschau).toContainText('1.000,00 €')
  await expect(vorschau).toContainText('1.005,00 €')
  await fall.getByRole('button', { name: 'Per E-Mail senden' }).click()
  await page.getByRole('dialog', { name: 'Mahnung Stufe 2 senden?' }).getByRole('button', { name: 'Per E-Mail senden' }).click()
  await expect(fall).toContainText('Alle Stufen gesendet')
  await expect(fall.getByTestId('verlauf')).toContainText('Stufe 2 · gesendet')
  await pruefen(page, isMobile)
})

test('Angebot: hochladen, annehmen und in eine Rechnung umwandeln; der Entwurf nennt das Angebot', async ({ page, isMobile }) => {
  const { h } = await mandant(page)
  await kunde(page, h)
  await page.goto('/#/einnahmen/angebote/hochladen')
  const s = page.getByRole('dialog', { name: 'Angebot hochladen' })
  await s.getByTestId('an-dokument').setInputFiles({ name: 'angebot.pdf', mimeType: 'application/pdf', buffer: pdf() })
  await expect(s.getByTestId('an-datei')).toContainText('angebot.pdf')
  await s.getByLabel('Kunde', { exact: true }).selectOption({ label: 'Beispiel AG' })
  await s.getByLabel('Nummer').fill('AN-0007')
  await s.getByLabel('Netto').fill('1000,00')
  await pruefen(page, isMobile)
  await s.getByRole('button', { name: 'Speichern' }).click()

  const an = page.getByRole('dialog', { name: 'AN-0007' })
  await expect(an.getByRole('button', { name: 'In Rechnung umwandeln' })).toBeDisabled()
  await an.getByRole('button', { name: 'angenommen' }).click()
  await expect(an.getByRole('button', { name: 'angenommen' })).toHaveAttribute('aria-pressed', 'true')
  await pruefen(page, isMobile)
  const angebot = page.url().split('/').at(-1)!
  await an.getByRole('button', { name: 'In Rechnung umwandeln' }).click()
  const ed = page.getByRole('dialog', { name: 'Rechnung schreiben' })
  await expect(ed.getByTestId('seite')).toContainText('Leistung laut Angebot AN-0007')
  const id = page.url().split('/').at(-1)!
  expect((await api(page.request, 'queries', 'rechnung.lesen', { rechnung_id: id }, h)).body.angebot_id).toBe(angebot)
})
