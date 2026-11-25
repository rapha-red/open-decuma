// Work 1 in the browser: Team and the invitation, the Freigabe asked for by a team member, Regeln
// (editor, test run, pause, "Immer so behandeln"), the Freigaberichtlinie, Schnittstellen, E-Mail for
// Belege and the notifications. The instance of this file runs with its clock set to 25 July 2026,
// after the Work 1 part of the seed, and the browser with the same day. Every test runs at 390 px
// and at 1280 px.
import type { APIRequestContext, Browser, Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, anmelden, link, neueAdresse, keinQuerscrollen, png, einliefern, lesung, faktorAn, stepUp, PASSWORT } from './hilfe'
import { starte } from './instanz'

const UHR = '2026-07-25T09:00:00Z'
const TAG = '2026-07-20'
const ERIKA = 'erika.muster@example.com'
const JONAS = 'jonas.beispiel@example.com'
const SEED_PW = 'muster-passwort-2026' // synthetic seed password, leakguard: allow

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

type H = Record<string, string>
const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
const zufall = () => crypto.randomUUID()

/** A second person in a browser of their own. */
async function zweite(browser: Browser, baseURL: string) {
  const ctx = await browser.newContext({ baseURL, locale: 'de-DE', reducedMotion: 'reduce', viewport: { width: 390, height: 844 } })
  const p = await ctx.newPage()
  await p.clock.setFixedTime(new Date(UHR))
  return { p, close: () => ctx.close() }
}

const seedMandant = async (r: APIRequestContext) => (await api(r, 'queries', 'mandant.liste', { pro_seite: 50 })).body.zeilen.find((m: { anzeigename: string }) => /Muster GmbH/.test(m.anzeigename)).mandant_id as string

test('Team: einladen, über den Link registrieren und annehmen, ein Recht fehlt, Nur lesen mit Rückgängig, Zugriff entziehen, ohne Verwalten kein API-Schlüssel', async ({ page, browser, baseURL }) => {
  const { mandant } = await konto(page, { mandant: 'Team Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  const email = neueAdresse()

  await page.goto('/#/konto/team')
  await expect(page.getByRole('table', { name: 'Team' })).toContainText('Inhaber')
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('link', { name: 'Zugriff erteilen' }).click()
  const sheet = page.getByRole('dialog', { name: 'Zugriff erteilen' })
  await sheet.getByLabel('E-Mail-Adresse').fill(email)
  await expect(sheet.getByRole('switch', { name: 'Verwalten' })).toBeChecked()
  await expect(sheet.getByRole('switch', { name: 'Darf Meldungen freigeben' })).not.toBeChecked()
  await a11y(page)
  await sheet.getByRole('switch', { name: 'Verwalten' }).uncheck()
  await sheet.getByRole('button', { name: 'Einladen' }).click()
  await expect(page.locator('.toast')).toContainText(`Einladung an ${email} gesendet.`)
  const zeile = page.getByRole('row', { name: new RegExp(email) })
  await expect(zeile).toContainText('Einladung offen')
  // Without SMTP (the mail sink of the test instance) a pending invitation offers its link only.
  await expect(zeile.getByRole('button', { name: /Link kopieren/ })).toBeVisible()
  await expect(zeile.getByRole('button', { name: /Erneut senden/ })).toHaveCount(0)
  await expect(zeile.getByRole('button', { name: /Zurückziehen/ })).toBeVisible()

  // The invited person: link from the mail sink, registration with the fixed address, in the Mandant.
  const b = await zweite(browser, baseURL!)
  await b.p.goto('/' + new URL(await link(page.request, email)).hash)
  await expect(b.p.getByRole('heading', { name: 'Einladung: Team Muster GmbH' })).toBeVisible()
  await a11y(b.p)
  await b.p.getByRole('button', { name: 'Annehmen' }).click()
  await expect(b.p).toHaveURL(/#\/einladung\/anmelden\?token=/)
  await expect(b.p.getByLabel('E-Mail-Adresse')).toHaveValue(email)
  await b.p.getByRole('link', { name: 'Registrieren' }).click()
  await b.p.getByLabel('Dein Name').fill('Toni Muster')
  await b.p.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await a11y(b.p)
  await b.p.getByRole('button', { name: 'Konto erstellen und annehmen' }).click()
  await expect(b.p).toHaveURL(/#\/startseite$/)
  await expect(b.p.locator('.als-team')).toContainText('Du arbeitest in Team Muster GmbH als Teammitglied')
  await expect(b.p.locator('.als-team')).toContainText('die Freigabe gibt der Inhaber')
  await keinQuerscrollen(b.p)
  // Without "Verwalten": Konto keeps the tab Du only, and an administration Command is refused.
  await b.p.goto('/#/konto/automatisierung')
  await expect(b.p.getByRole('navigation', { name: 'Konto' }).getByRole('link')).toHaveText(['Du'])
  const r = await api(b.p.request, 'commands', 'regel.anlegen', { regel: { name: 'x', art: 'automatisierung', ausloeser: 'buchung.gebucht', bedingung: null, aktion: { command: 'webhook.senden', payload: {} } } }, h)
  expect(r.status).toBe(403)
  expect(r.body.code).toBe('not_allowed')
  expect(r.body.next_step).toMatch(/Inhaber/)
  // An API-Schlüssel needs Verwalten too (a key ending with the Zugriff: cargo test work1).
  await faktorAn(b.p.request)
  const schluessel = await api(b.p.request, 'commands', 'api_schluessel.anlegen', { bezeichnung: 'Toni', freigabeklassen: [] }, h)
  expect(schluessel.status).toBe(403)
  ok(await api(b.p.request, 'commands', 'geschaeftspartner.anlegen', { rollen: ['lieferant'], name: 'Muster Lieferant GmbH', strasse: 'Weg 1', plz: '12345', ort: 'Musterstadt' }, h))

  // "Nur lesen" applies on the next request; "Rückgängig" restores the switches.
  const buchen = () => api(b.p.request, 'commands', 'buchung.stornieren', { buchung_id: zufall() }, h)
  expect((await buchen()).body.code).not.toBe('not_allowed')
  await page.reload()
  const mitglied = page.getByRole('row', { name: /Toni Muster/ })
  await expect(mitglied).toContainText('Arbeitet mit')
  await mitglied.getByRole('button', { name: /^Nur lesen/ }).click()
  await expect(page.locator('.toast')).toContainText('Toni Muster darf nur noch lesen.')
  expect((await buchen()).body.code).toBe('not_allowed')
  await page.locator('.toast').getByRole('button', { name: 'Rückgängig' }).click()
  await expect(mitglied).toContainText('Arbeitet mit')
  expect((await buchen()).body.code).not.toBe('not_allowed')

  // The detail sheet: the switches and what the person did.
  await mitglied.getByRole('link', { name: 'Toni Muster' }).click()
  const detail = page.getByRole('dialog', { name: 'Toni Muster' })
  await expect(detail.getByRole('switch', { name: 'Sieht und bearbeitet die Bücher' })).toBeDisabled()
  await expect(detail).toContainText('Geschäftspartner angelegt')
  await a11y(page)
  await detail.getByRole('button', { name: 'Zugriff entziehen' }).click()
  await page.getByRole('dialog', { name: 'Zugriff von Toni Muster entziehen?' }).getByRole('button', { name: 'Zugriff entziehen' }).click()
  await expect(page.locator('.toast')).toContainText('Zugriff von Toni Muster entzogen.')
  const danach = await api(b.p.request, 'queries', 'mandant.lesen', {}, h)
  expect(danach.status).toBe(404)
  await b.close()
})

test('Einladung: ungültiger Link, zurückgezogen, angemeldet mit einer anderen Adresse', async ({ page, browser, baseURL }) => {
  const { mandant } = await konto(page, { mandant: 'Link Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  const b = await zweite(browser, baseURL!)
  await b.p.goto('/#/einladung?token=kaputt')
  await expect(b.p.getByRole('heading', { name: 'Dieser Link ist ungültig' })).toBeVisible()

  const weg = neueAdresse()
  const e1 = await api(page.request, 'commands', 'zugriff.einladen', { email: weg }, h)
  ok(e1)
  ok(await api(page.request, 'commands', 'einladung.zurueckziehen', { einladung_id: e1.body.einladung_id }, h))
  await b.p.goto('/' + new URL(e1.body.link).hash)
  await expect(b.p.getByRole('heading', { name: 'Diese Einladung wurde zurückgezogen' })).toBeVisible()
  await a11y(b.p)

  // Signed in as someone else: the invitation names both addresses and offers to switch.
  const e2 = await api(page.request, 'commands', 'zugriff.einladen', { email: neueAdresse() }, h)
  ok(e2)
  await konto(b.p)
  await b.p.goto('/' + new URL(e2.body.link).hash)
  await b.p.getByRole('button', { name: 'Annehmen' }).click()
  await expect(b.p.getByRole('heading', { name: 'Du bist mit einer anderen Adresse angemeldet' })).toBeVisible()
  await expect(b.p.getByRole('button', { name: 'Abmelden und mit der eingeladenen Adresse anmelden' })).toBeVisible()
  await keinQuerscrollen(b.p)
  await b.close()
})

test('Freigabe: ein Teammitglied ohne das Recht fragt an, der Inhaber wird einmal benachrichtigt', async ({ page, browser, baseURL }) => {
  await anmelden(page, JONAS, SEED_PW)
  await expect(page).toHaveURL(/#\/startseite$/)
  await page.goto('/#/steuern/ustva-2026-06/freigabe')
  await expect(page.getByRole('button', { name: 'Freigabe anfragen' })).toBeVisible()
  await expect(page.getByRole('button', { name: /freigeben/i })).toHaveCount(0)
  await a11y(page)
  await page.getByRole('button', { name: 'Freigabe anfragen' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Freigabe angefragt am' })).toBeVisible()
  await keinQuerscrollen(page)

  const b = await zweite(browser, baseURL!)
  await anmelden(b.p, ERIKA, SEED_PW)
  await expect(b.p).toHaveURL(/#\/startseite$/)
  const h = { 'Decuma-Mandant': await seedMandant(b.p.request) }
  const n = (await api(b.p.request, 'queries', 'benachrichtigung.liste', { filter: { anlass: ['freigabe_angefragt'] } }, h)).body
  expect(n.zeilen.filter((x: { link: string }) => x.link?.includes('ustva-2026-06'))).toHaveLength(1)
  // The bell and the notification centre show it.
  await b.p.goto('/#/benachrichtigungen')
  await expect(b.p.getByRole('heading', { name: 'Benachrichtigungen' })).toBeVisible()
  await expect(b.p.getByTestId('benachrichtigung').filter({ hasText: 'Freigabe angefragt' }).first()).toBeVisible()
  await a11y(b.p)
  await keinQuerscrollen(b.p)
  await b.close()
})

test('Regel im Editor: derselbe Datensatz wie über die API, als Satz; einschalten ohne Probelauf warnt, mit Probelauf nicht', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Regel Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  await page.goto('/#/konto/automatisierung')
  await expect(page.getByRole('heading', { name: 'Regeln', exact: true })).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('link', { name: 'Regel erstellen' }).click()
  const sheet = page.getByRole('dialog', { name: 'Regel erstellen' })
  await sheet.getByLabel('Name').fill('Energie buchen')
  await sheet.getByLabel('Art', { exact: true }).selectOption('kontierungsregel')
  await sheet.getByLabel('Ereignis').selectOption('vorgang.bereit')
  await sheet.getByRole('button', { name: 'Bedingung hinzufügen' }).click()
  await sheet.getByLabel('Feld').selectOption('aussteller')
  await sheet.getByLabel('Vergleich').selectOption('enthaelt')
  await sheet.getByLabel('Wert').fill('Muster Energie')
  await sheet.getByLabel('Eingaben des Befehls (JSON)').fill('{"vorgang_id": "{{vorgang_id}}"}')
  await a11y(page)
  await sheet.getByRole('button', { name: 'Regel anlegen' }).click()
  await expect(page).toHaveURL(/#\/konto\/automatisierung\/regeln\/[0-9a-f-]{36}$/)
  const id = page.url().split('/').at(-1)!
  // The sentence comes in the language of the request (the app sends de).
  const regel = (await api(page.request, 'queries', 'regel.lesen', { regel_id: id }, { ...h, 'Accept-Language': 'de' })).body
  const detail = page.getByRole('dialog', { name: 'Energie buchen' })
  await expect(detail.getByTestId('satz')).toHaveText(regel.satz)
  expect(regel.satz).toContain('Muster Energie')
  // Command and payload only behind "Experte" (D-262).
  await detail.getByText('Experte: Befehl und Eingaben').click()
  const json = JSON.parse(await detail.getByTestId('regel-json').inputValue())
  expect(json).toEqual({ name: regel.name, art: regel.art, ausloeser: regel.ausloeser, bedingung: regel.bedingung, aktion: regel.aktion })
  // One created through the API reads the same in the list.
  const viaApi = await api(page.request, 'commands', 'regel.anlegen', { regel: json }, { ...h, 'Accept-Language': 'de' })
  ok(viaApi)
  expect(viaApi.body.satz).toBe(regel.satz)

  await detail.getByRole('switch', { name: 'pausiert' }).check()
  await expect(detail.locator('[data-code="regel_ungetestet"]')).toBeVisible()
  await detail.getByRole('switch', { name: 'an' }).uncheck()
  await detail.getByRole('button', { name: 'Gegen die letzten 90 Tage testen' }).click()
  await expect(detail.getByTestId('treffer')).toContainText('Hätte nie gegriffen')
  await detail.getByRole('switch', { name: 'pausiert' }).check()
  await expect(detail.getByRole('switch', { name: 'an' })).toBeChecked()
  await expect(detail.locator('[data-code="regel_ungetestet"]')).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Probelauf gegen den Seed: die Anzahl der Fälle, die Datenbank bleibt gleich; was die Regel getan hat', async ({ page }) => {
  await anmelden(page, ERIKA, SEED_PW)
  await expect(page).toHaveURL(/#\/startseite$/)
  const h = { 'Decuma-Mandant': await seedMandant(page.request) }
  const regeln = (await api(page.request, 'queries', 'regel.liste', {}, { ...h, 'Accept-Language': 'de' })).body.zeilen
  const r = regeln.find((x: { name: string }) => x.name === 'Kontierung Telefon Muster AG')
  const zaehlen = async () => [(await api(page.request, 'queries', 'journal.liste', {}, h)).body.alle, (await api(page.request, 'queries', 'eingang.liste', {}, h)).body.alle, (await api(page.request, 'queries', 'regel.verlauf', { regel_id: r.regel_id }, h)).body.length]
  const vorher = await zaehlen()
  const soll = (await api(page.request, 'queries', 'regel.testen', { regel: { name: r.name, art: r.art, ausloeser: r.ausloeser, bedingung: r.bedingung, aktion: r.aktion } }, h)).body

  await page.goto('/#/konto/automatisierung')
  await page.getByRole('link', { name: r.satz }).click()
  const detail = page.getByRole('dialog', { name: 'Kontierung Telefon Muster AG' })
  await detail.getByRole('button', { name: 'Gegen die letzten 90 Tage testen' }).click()
  await expect(detail.getByTestId('treffer')).toContainText(`Hätte ${soll.treffer}-mal gegriffen`)
  expect(soll.treffer).toBe(3)
  expect(await zaehlen()).toEqual(vorher)
  // What it did: exactly the Commands of the Command-Log for it, each Buchung opens on its own.
  const taten = (await api(page.request, 'queries', 'regel.verlauf', { regel_id: r.regel_id }, h)).body
  await expect(detail.getByRole('region', { name: 'Was die Regel getan hat' }).locator('li')).toHaveCount(taten.length)
  await expect(detail.getByRole('link', { name: 'Buchung öffnen' })).toHaveCount(taten.filter((x: { objekt: { buchung_id?: string } }) => x.objekt.buchung_id).length)
  await expect(detail).not.toContainText('Alle rückgängig')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Immer so behandeln: die Kontierungsregel bucht den zweiten gleichen Beleg, der Vorgang nennt die Regel', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Kontierung Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  ok(await api(page.request, 'commands', 'stammdaten.ab_setzen', { gueltig_ab: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  const k = (await api(page.request, 'queries', 'kategorie.liste', { datum: TAG, richtung: 'ausgabe' })).body.eintraege.find((x: { steuerschluessel: Record<string, string> }) => Object.keys(x.steuerschluessel).some((s) => Number(s) === 19))
  const satz = Object.keys(k.steuerschluessel).find((s) => Number(s) === 19)!
  const felder = {
    aussteller: { wert: 'Strom Muster AG', zustand: 'gelesen' },
    belegdatum: { wert: TAG, zustand: 'gelesen' },
    leistungsdatum: { wert: TAG, zustand: 'gelesen' },
    brutto: { wert: '119.00', zustand: 'gelesen' },
    zeilen: [{ kategorie: { wert: k.schluessel, zustand: 'gelesen' }, steuersatz: { wert: satz, zustand: 'gelesen' }, brutto: { wert: '119.00', zustand: 'gelesen' } }],
  }
  const [a, b] = [png(), png()]
  await lesung(page.request, a, felder)
  await lesung(page.request, b, { ...felder, rechnungsnummer: { wert: 'RE-2', zustand: 'gelesen' } })
  const erst = await einliefern(page.request, mandant!, [a])
  await page.goto(`/#/eingang/${erst.vorgang_id}`)
  const sheet = page.getByRole('dialog')
  await sheet.getByRole('button', { name: 'Passt, buchen' }).click()
  const immer = sheet.getByTestId('immer-so')
  await expect(immer).toContainText('Strom Muster AG')
  await a11y(page)
  await immer.getByRole('button', { name: 'Immer so behandeln' }).click()
  await expect(sheet.getByRole('status').filter({ hasText: 'Kontierungsregel angelegt' })).toBeVisible()

  const zweit = await einliefern(page.request, mandant!, [b])
  await expect.poll(async () => (await api(page.request, 'queries', 'vorgang.lesen', { vorgang_id: zweit.vorgang_id }, h)).body.zustand, { timeout: 20_000 }).toBe('gebucht')
  const v = (await api(page.request, 'queries', 'vorgang.lesen', { vorgang_id: zweit.vorgang_id }, h)).body
  expect(v.gebucht_von.kind).toBe('regel')
  await page.goto(`/#/eingang/${zweit.vorgang_id}`)
  await expect(page.getByRole('dialog').getByRole('link', { name: 'Strom Muster AG' })).toBeVisible()
  await expect(page.getByRole('dialog')).toContainText('Gebucht durch Regel')
  await keinQuerscrollen(page)
})

test('Freigaberichtlinie: Bedingung bis Betrag, die Zeile Übermittlung ist fest', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Richtlinie Muster GmbH' })
  const h: H = { 'Decuma-Mandant': mandant! }
  await page.goto('/#/konto/automatisierung/freigaberichtlinie')
  const sheet = page.getByRole('dialog', { name: 'Freigaberichtlinie' })
  await sheet.getByLabel('Buchung, Regel', { exact: true }).selectOption('darf_allein')
  await sheet.getByLabel('Buchung, Regel: bis Betrag').fill('100,00')
  await sheet.getByLabel('Buchung, Regel: bis Betrag').blur()
  const zelle = async () => (await api(page.request, 'queries', 'freigaberichtlinie.tabelle', {}, h)).body.zeilen[0].zellen.regel
  await expect.poll(async () => Number((await zelle()).bis_betrag)).toBe(100)
  expect((await zelle()).entscheidung).toBe('darf_allein')
  const fest = sheet.getByRole('row', { name: /Übermittlung/ })
  await expect(fest).toContainText('nur ein Mensch des Mandanten')
  await expect(fest.getByRole('combobox')).toHaveCount(0)
  expect((await api(page.request, 'commands', 'freigaberichtlinie.zelle_setzen', { freigabeklasse: 'filing', spalte: 'regel', entscheidung: 'darf_allein' }, h)).body.code).toBe('validation')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Schnittstellen: Webhook anlegen zeigt das Geheimnis einmal, eine interne Adresse wird abgelehnt, Ereignisse und Eingangsadresse', async ({ page }) => {
  await konto(page, { mandant: 'Hook Muster GmbH' })
  await page.goto('/#/konto/automatisierung/schnittstellen/webhooks/neu')
  const sheet = page.getByRole('dialog', { name: 'Webhook anlegen' })
  await sheet.getByLabel('Adresse (https)').fill('https://10.0.0.1/hook')
  await sheet.getByRole('checkbox', { name: /buchung\.gebucht/ }).check()
  await sheet.getByRole('button', { name: 'Anlegen' }).click()
  await expect(sheet.locator('.refusal')).toHaveAttribute('data-code', 'validation')
  await sheet.getByLabel('Adresse (https)').fill('https://1.1.1.1/hook')
  await sheet.getByRole('button', { name: 'Anlegen' }).click()
  const geheim = (await sheet.getByTestId('geheimnis').textContent())!
  expect(geheim.length).toBeGreaterThan(20)
  await a11y(page)
  await sheet.getByRole('link', { name: 'Fertig' }).click()
  await expect(page.locator('.mono', { hasText: 'https://1.1.1.1/hook' })).toBeVisible()
  await expect(page.getByText(geheim)).toHaveCount(0)
  await page.getByRole('button', { name: 'Eingangsadresse anlegen' }).click()
  await expect(page.getByTestId('geheimnis')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByRole('link', { name: 'Ereignisse' }).click()
  await expect(page.getByRole('table', { name: 'Ereignisse' })).toBeAttached()
  await expect(page.getByRole('searchbox', { name: 'Ereignisse durchsuchen' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Export' })).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  // An API-Schlüssel created in the app without a second factor: the shared step-up sheet, then the secret.
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel/neu')
  const ks = page.getByRole('dialog', { name: 'Schlüssel erstellen' })
  await ks.getByLabel('Bezeichnung').fill('Shop Muster')
  await ks.getByRole('button', { name: 'Schlüssel erstellen' }).click()
  await stepUp(page)
  await expect(ks.getByTestId('geheimnis')).toBeVisible()
})

test('E-Mail für Belege: Adresse auf der Karte mit Kopieren, die Nachrichten des Seeds mit ihrem Ergebnis', async ({ page }) => {
  await anmelden(page, ERIKA, SEED_PW)
  await expect(page).toHaveURL(/#\/startseite$/)
  await page.goto('/#/konto/unternehmen')
  await expect(page.locator('.card')).toContainText('Belege per E-Mail:')
  await page.getByRole('link', { name: /E-Mail für Belege/ }).click()
  const sheet = page.getByRole('dialog', { name: 'E-Mail für Belege' })
  await expect(sheet.getByTestId('email-adresse')).toContainText('@')
  await expect(sheet.locator('[data-ergebnis="angenommen"]')).toHaveCount(1)
  await expect(sheet.locator('[data-ergebnis="abgelehnt"]', { hasText: 'Absender nicht erlaubt' })).toHaveCount(1)
  await expect(sheet.locator('[data-ergebnis="abgelehnt"]', { hasText: 'kein Anhang' })).toHaveCount(1)
  await expect(sheet.getByRole('radio', { name: 'Nur diese Absender' })).toBeChecked()
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Benachrichtigungen: ein Anlass aus bleibt aus; Push nur mit dem Schalter der Installation', async ({ page }) => {
  await konto(page, { mandant: 'Glocke Muster GmbH' })
  await page.goto('/#/konto/du/benachrichtigungen')
  const sheet = page.getByRole('dialog', { name: 'Benachrichtigungen' })
  await expect(sheet.getByRole('switch', { name: 'Rückfrage: E-Mail' })).toBeChecked()
  // web_push is off in this installation: no push column, no permission step.
  await expect(sheet.getByText('Push auf diesem Gerät')).toHaveCount(0)
  await a11y(page)
  await sheet.getByRole('switch', { name: 'Rückfrage: E-Mail' }).uncheck()
  await sheet.getByLabel(/Erinnern, wenn eine Frist/).fill('10')
  await sheet.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.locator('.toast')).toContainText('Gespeichert.')
  const e = (await api(page.request, 'queries', 'benachrichtigung.einstellungen', {})).body
  expect(e.frist_vorlauf_tage).toBe(10)
  expect(e.anlaesse.find((a: { anlass: string }) => a.anlass === 'rueckfrage_offen').email).toBe(false)
  await page.goto('/#/benachrichtigungen')
  await expect(page.getByRole('heading', { name: 'Nichts Neues' })).toBeVisible()
  await keinQuerscrollen(page)
})

test.describe('in English', () => {
  test('Team, Regeln and the Freigaberichtlinie in English', async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('decuma.sprache', 'en'))
    await konto(page, { mandant: 'English Muster GmbH', sprache: 'en' })
    await page.goto('/#/konto/team')
    await expect(page.getByRole('link', { name: 'Grant Zugriff' })).toBeVisible()
    await page.goto('/#/konto/automatisierung/freigaberichtlinie')
    await expect(page.getByRole('dialog', { name: 'Freigaberichtlinie' })).toContainText('only a human of the Mandant')
    await a11y(page)
    await keinQuerscrollen(page)
  })
})
