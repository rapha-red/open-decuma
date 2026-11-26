// Mandant: Privat with two Personen, questionnaire and readiness, switcher, table, flags, deletion.
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { test, expect, a11y, api, konto, keinQuerscrollen, faktorAn, PASSWORT } from './hilfe'
import { starte } from './instanz'
import { ROUTES } from '../src/lib/routes'
import { S } from '../src/lib/strings'

test('Privatperson mit zwei Personen: natürliche Person ohne Betrieb, Startseite mit der Einkommensteuererklärung, kein Chat', async ({ page }) => {
  await konto(page)
  await page.goto('/#/start')
  await page.getByRole('button', { name: 'Für meinen Privathaushalt' }).click()
  await page.getByLabel('Vorname', { exact: true }).fill('Erika')
  await page.getByLabel('Nachname', { exact: true }).fill('Muster')
  await page.getByLabel('Wir geben die Erklärung zu zweit ab').check()
  await page.getByLabel('Vorname der zweiten Person').fill('Max')
  await page.getByLabel('Nachname der zweiten Person').fill('Muster')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await a11y(page)
  await page.getByRole('button', { name: 'Haushalt anlegen' }).click()
  await page.getByRole('link', { name: 'In die App' }).click()

  const m = (await api(page.request, 'queries', 'mandant.liste')).body.zeilen[0]
  expect(m.mandantenart).toBe('natuerliche_person')
  const info = (await api(page.request, 'queries', 'mandant.lesen', {}, { 'Decuma-Mandant': m.mandant_id })).body
  expect(info.personen).toHaveLength(2)
  expect(info.betriebe).toHaveLength(0)

  // The household's Startseite: its Einkommensteuererklärung with the next step (Privat 1).
  await expect(page.getByRole('heading', { name: 'Einkommensteuererklärung 2025' })).toBeVisible()
  await expect(page.locator('.naechster')).toContainText('Personen')
  await expect(page.getByText(/chat/i)).toHaveCount(0)
  await a11y(page)
  // No route and no Command for the chat.
  expect(ROUTES.filter((r) => /chat/i.test(r))).toEqual([])
  const openapi = JSON.parse(readFileSync(resolve(import.meta.dirname, '../../openapi/openapi.json'), 'utf8'))
  expect(Object.keys(openapi.paths).filter((p) => /chat/i.test(p))).toEqual([])
})

// D-290: "Mandant" stays the term of the API; the app says what the answer to "Wofür nutzt du Decuma?" says.
test('Nutzung: der Nächste Schritt ohne Mandant spricht je nach Antwort von Unternehmen, Haushalt oder Mandant', async ({ page }) => {
  await konto(page)
  for (const [nutzung, satz, knopf] of [
    ['unternehmen', 'Leg dein Unternehmen an.', 'Unternehmen anlegen'],
    ['haushalt', 'Leg deinen Haushalt an.', 'Haushalt anlegen'],
    ['mehrere', 'Leg deinen Mandanten an.', 'Mandant anlegen'],
  ] as const) {
    await api(page.request, 'commands', 'account.nutzung_setzen', { nutzung })
    await page.goto('/#/konto/unternehmen')
    await page.reload()
    await expect(page.locator('.naechster')).toContainText(satz)
    await expect(page.locator('.naechster').getByRole('link', { name: knopf })).toBeVisible()
  }
})

test('Nutzung: mit einem Mandanten heißt der Umschalter Unternehmen, mit zwei Mandant', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Erste Muster GmbH' })
  const seite = isMobile ? '/#/mehr' : '/#/startseite' // on the phone the switcher sits on Mehr
  await page.goto(seite)
  await expect(page.getByRole('combobox', { name: 'Unternehmen' })).toBeVisible()
  await api(page.request, 'commands', 'mandant.anlegen', { anzeigename: 'Zweite Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.reload()
  await expect(page.getByRole('combobox', { name: 'Mandant' })).toBeVisible()
})

// The shell's navigation follows what the onboarding created: a natürliche Person with a Betrieb
// (Freiberufler, Gewerbe) keeps books like a company; only a household without one gets the private part.
// A Selbstständige confirms the proposed Einnahmenüberschussrechnung; a GmbH or UG is not asked (Bilanz).
const BUECHER = ['Startseite', 'Eingang', 'Einnahmen', 'Ausgaben', 'Steuern', 'Belege', 'Auswertungen', 'Lohn']
for (const [pfad, art, form, desktop, phone] of [
  ['GmbH', /^Unternehmen/, 'GmbH', BUECHER, ['Startseite', 'Eingang', '', 'Steuern', 'Mehr']],
  ['UG', /^Unternehmen/, 'UG (haftungsbeschränkt)', BUECHER, ['Startseite', 'Eingang', '', 'Steuern', 'Mehr']],
  ['Freiberufler', /^Selbstständig/, 'Freiberuflich', BUECHER, ['Startseite', 'Eingang', '', 'Steuern', 'Mehr']],
  ['Gewerbe-Einzelunternehmen', /^Selbstständig/, 'Gewerbe', BUECHER, ['Startseite', 'Eingang', '', 'Steuern', 'Mehr']],
  ['Haushalt', null, null, ['Startseite', 'Steuererklärung', 'Belege'], ['Startseite', 'Belege', '', 'Steuererklärung', 'Mehr']],
] as const) {
  test(`Onboarding ${pfad}: die Navigation zeigt, was zu dieser Art gehört`, async ({ page, isMobile }) => {
    await konto(page)
    await page.goto('/#/start')
    await page.getByRole('button', { name: art ? 'Für mein Unternehmen' : 'Für meinen Privathaushalt' }).click()
    if (art) {
      await page.getByRole('button', { name: art }).click()
      await page.getByRole('button', { name: form!, exact: true }).click()
    }
    await page.getByLabel('Vorname', { exact: true }).fill('Erika')
    await page.getByLabel('Nachname', { exact: true }).fill('Muster')
    await page.getByRole('button', { name: 'Weiter' }).click()
    const selbst = art?.source === '^Selbstständig'
    if (art) {
      await page.getByLabel(/^Name (des Unternehmens|deines Betriebs)$/).fill('Muster ' + pfad)
      await page.getByRole('button', { name: 'Weiter' }).click()
      if (selbst) await page.getByRole('button', { name: /^Einnahmenüberschussrechnung · Vorschlag/ }).click()
      await page.getByRole('button', { name: 'Ja', exact: true }).click()
      await page.getByRole('button', { name: /^Jedes Quartal/ }).click()
    }
    await page.getByRole('button', { name: art ? 'Unternehmen anlegen' : 'Haushalt anlegen' }).click()
    await page.getByRole('link', { name: 'In die App' }).click()
    const links = page.locator(isMobile ? 'nav.mbar a' : 'nav.side ul a')
    await expect(links).toHaveCount((isMobile ? phone : desktop).length)
    expect((await links.allInnerTexts()).map((x) => x.trim())).toEqual(isMobile ? phone : desktop)
    const m = (await api(page.request, 'queries', 'mandant.liste')).body.zeilen[0].mandant_id
    const e = (await api(page.request, 'queries', 'steuern.einstellungen', {}, { 'Decuma-Mandant': m })).body
    if (art) expect(e.gewinnermittlung).toBe(selbst ? 'einnahmenueberschuss' : 'bilanz')
  })
}

test('Haushalt mit Betrieb: bleibt bei der privaten Navigation und nennt den Betrieb auf der Startseite', async ({ page, isMobile }) => {
  await konto(page)
  const r = page.request
  const m = (await api(r, 'commands', 'mandant.anlegen', { anzeigename: 'Erika Muster', mandantenart: 'natuerliche_person', personen: [{ vorname: 'Erika', nachname: 'Muster' }], haushalt: true })).body
  expect((await api(r, 'commands', 'betrieb.anlegen', { bezeichnung: 'Muster Fotografie', person_id: m.personen[0], taetigkeitsart: 'freiberuflich' }, { 'Decuma-Mandant': m.mandant_id })).status).toBe(200)
  await page.goto('/#/startseite')
  await expect(page.getByTestId('hh-betriebe')).toContainText('Muster Fotografie')
  const links = page.locator(isMobile ? 'nav.mbar a' : 'nav.side ul a')
  expect((await links.allInnerTexts()).map((x) => x.trim())).toEqual(isMobile ? ['Startseite', 'Belege', '', 'Steuererklärung', 'Mehr'] : ['Startseite', 'Steuererklärung', 'Belege'])
})

test('Fragebogen: Steuernummer macht bereit, späteres Gilt ab lässt den früheren Wert stehen', async ({ page }) => {
  const { mandant } = await konto(page, { mandant: 'Muster GmbH' })
  await page.goto('/#/konto/unternehmen/ust')
  await a11y(page)
  await page.getByRole('radio', { name: /Jedes Quartal/ }).check()
  await page.getByRole('radio', { name: /Soll-Versteuerung/ }).check()
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.locator('.verlauf li', { hasText: 'Jedes Quartal' })).toHaveCount(1)
  await page.getByRole('button', { name: 'Schließen' }).click()
  await expect(page.locator('.bereit')).not.toContainText(': ja.')

  await page.goto('/#/konto/unternehmen/firma')
  await page.getByLabel('Finanzamt').fill('Finanzamt Musterstadt')
  await page.getByLabel('Steuernummer').fill('12/345/67890') // leakguard: allow
  await a11y(page)
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page).toHaveURL(/#\/konto\/unternehmen$/)
  await expect(page.locator('.bereit')).toContainText('Bereit für die Umsatzsteuer-Voranmeldung: ja.')
  await a11y(page)

  // Monthly from the first of next year on: the quarterly value stays below.
  const jahr = new Date().getFullYear() + 1
  await page.goto('/#/konto/unternehmen/ust')
  await page.getByRole('radio', { name: /Jeden Monat/ }).check()
  await page.getByLabel('Gilt ab').fill(`${jahr}-01-01`)
  await page.getByRole('button', { name: 'Speichern' }).click()
  const verlauf = page.locator('.verlauf li')
  await expect(verlauf.filter({ hasText: 'Jeden Monat' })).toHaveCount(1)
  await expect(verlauf.filter({ hasText: 'Jedes Quartal' })).toHaveCount(1)
  expect(mandant).toBeTruthy()
})

test('Zwei Mandanten: der Umschalter wechselt die Karte, keine Anfrage trägt danach die andere Id', async ({ page, isMobile }) => {
  const { mandant: erster } = await konto(page, { mandant: 'Erste Muster GmbH' })
  await api(page.request, 'commands', 'mandant.anlegen', { anzeigename: 'Zweite Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('/#/konto/unternehmen')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id!), erster)
  await page.reload()
  await expect(page.locator('.card-name')).toHaveText('Erste Muster GmbH')
  const nachher: string[] = []
  let gewechselt = false
  page.on('request', (r) => gewechselt && nachher.push(r.headers()['decuma-mandant'] ?? ''))
  // The phone has the switcher on Mehr; the desktop in the sidebar. Both are the select named Mandant.
  if (isMobile) await page.goto('/#/mehr')
  gewechselt = true
  await page.getByRole('combobox', { name: 'Mandant' }).selectOption({ label: 'Zweite Muster UG' })
  if (isMobile) await page.goto('/#/konto/unternehmen')
  await expect(page.locator('.card-name')).toHaveText('Zweite Muster UG')
  await a11y(page)
  expect(nachher.length).toBeGreaterThan(0)
  expect(nachher.filter((h) => h === erster)).toEqual([])

  await page.goto('/#/konto/unternehmen/mandanten')
  await expect(page.getByRole('table', { name: 'Mandanten' })).toContainText('Erste Muster GmbH')
  await a11y(page)
})

test('Tabelle: Sortierung, Textfilter und Seite in der URL, CSV genau der gefilterten Zeilen, Liste am Telefon', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Alpha Muster GmbH' })
  for (const n of ['Beta Muster UG', 'Gamma Muster GmbH']) await api(page.request, 'commands', 'mandant.anlegen', { anzeigename: n, mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('/#/konto/unternehmen/mandanten?sort=-anzeigename&q=GmbH')
  const tabelle = page.getByRole('table', { name: 'Mandanten' })
  await expect(tabelle.locator('tbody tr')).toHaveCount(2)
  await expect(tabelle.locator('tbody tr').first()).toContainText('Gamma')
  await page.reload()
  await expect(tabelle.locator('tbody tr')).toHaveCount(2)
  await expect(tabelle.locator('tbody tr').first()).toContainText('Gamma')
  await expect(page.getByText('2 von 3')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  await page.getByRole('button', { name: 'Exportieren' }).click()
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('button', { name: 'CSV' }).click()])
  const csv = readFileSync((await download.path())!, 'utf8')
  expect(csv).toContain('Alpha Muster GmbH')
  expect(csv).toContain('Gamma Muster GmbH')
  expect(csv).not.toContain('Beta Muster UG')

  if (isMobile) {
    // A list of two-line rows: the head is hidden and no row is wider than the screen.
    await expect(tabelle.locator('thead')).toBeHidden()
    await keinQuerscrollen(page)
  }

  // The list of API-Schlüssel uses the same table, without export menu.
  const alpha = (await api(page.request, 'queries', 'mandant.liste')).body.zeilen.find((m: { anzeigename: string }) => m.anzeigename === 'Alpha Muster GmbH').mandant_id
  await faktorAn(page.request)
  for (const n of ['Shop', 'Zeiterfassung']) await api(page.request, 'commands', 'api_schluessel.anlegen', { bezeichnung: n, freigabeklassen: [] }, { 'Decuma-Mandant': alpha })
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), alpha)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel?q=Shop')
  await page.reload()
  const schluessel = page.getByRole('table', { name: 'API-Schlüssel' })
  await expect(schluessel.locator('tbody tr')).toHaveCount(1)
  await expect(page.getByRole('button', { name: 'Exportieren' })).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Feature-Flag: ohne eric fehlt die Zeile samt Text, mit eric ist sie da', async ({ page, browser }) => {
  const zeile = S['flag.eric.wert'].de
  await konto(page, { mandant: 'Muster GmbH' })
  await page.goto('/#/konto/unternehmen')
  await expect(page.locator('.card-name')).toBeVisible()
  expect(await page.locator('body').innerText()).not.toContain(zeile)
  await expect(page.locator('[data-flag="eric"]')).toHaveCount(0)

  const mit = await starte(['--flags', 'eric'])
  // The instance with the flag on is another origin: its own browser context.
  const ctx = await browser.newContext({ viewport: page.viewportSize()!, reducedMotion: 'reduce' })
  try {
    const page = await ctx.newPage()
    await page.request.post(`${mit.url}/v1/commands/account.registrieren`, { headers: { 'X-Decuma-Client': 'web' }, data: { payload: { email: 'flag@example.com', passwort: PASSWORT } } })
    const post = await (await page.request.get(`${mit.url}/dev/post`)).json()
    const token = new URL(post[post.length - 1].link.replace('/#/', '/')).searchParams.get('token')
    const h = { 'X-Decuma-Client': 'web' }
    await page.request.post(`${mit.url}/v1/commands/account.email_bestaetigen`, { headers: h, data: { payload: { token } } })
    await page.request.post(`${mit.url}/v1/commands/sitzung.anmelden`, { headers: h, data: { payload: { email: 'flag@example.com', passwort: PASSWORT } } })
    await page.request.post(`${mit.url}/v1/commands/mandant.anlegen`, { headers: h, data: { payload: { anzeigename: 'Muster GmbH', mandantenart: 'juristische_person', rechtsform: 'gmbh' } } })
    await page.goto(`${mit.url}/#/konto/unternehmen`)
    await expect(page.locator('[data-flag="eric"]')).toContainText(zeile)
    await a11y(page)
  } finally {
    await ctx.close()
    await mit.stop()
  }
})

test('Löschen: der Dialog nennt den Mandanten, lehnt ein falsches Passwort ab, danach fehlt er im Umschalter', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Bleibt Muster GmbH' })
  await faktorAn(page.request)
  const zweiter = (await api(page.request, 'commands', 'mandant.anlegen', { anzeigename: 'Weg Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })).body.mandant_id
  await page.goto('/#/konto/unternehmen')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), zweiter)
  await page.goto('/#/konto/unternehmen/daten')
  await page.reload()
  await expect(page.getByRole('heading', { name: 'Daten', exact: true })).toBeVisible()
  await a11y(page)
  await page.getByRole('button', { name: 'Mandant löschen' }).click()
  const dialog = page.getByRole('dialog', { name: 'Weg Muster UG löschen?' })
  await expect(dialog).toContainText('Weg Muster UG')
  await expect(dialog).toContainText('Erstell vorher einen Export')
  await a11y(page)
  await dialog.getByLabel('Passwort', { exact: true }).fill('falsches-Passwort-1')
  await dialog.getByRole('button', { name: 'Mandant löschen' }).click()
  await expect(dialog.locator('.refusal[data-code="not_allowed"]')).toBeVisible()
  await dialog.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await dialog.getByRole('button', { name: 'Mandant löschen' }).click()
  // Deleted without an export of today: the warning arrives as it is.
  await expect(page.getByRole('status').filter({ hasText: 'Weg Muster UG' }).first()).toBeVisible()
  await expect(page).toHaveURL(/#\/konto\/unternehmen$/)
  await expect(page.locator('.card-name')).toHaveText('Bleibt Muster GmbH')
  if (isMobile) {
    await page.goto('/#/mehr')
    await expect(page.locator('.rows button', { hasText: 'Weg Muster UG' })).toHaveCount(0)
  } else await expect(page.locator('#mandant-side option', { hasText: 'Weg Muster UG' })).toHaveCount(0)
  const liste = (await api(page.request, 'queries', 'mandant.liste')).body.zeilen
  expect(liste.map((m: { anzeigename: string }) => m.anzeigename)).toEqual(['Bleibt Muster GmbH'])
})

test('Ohne Mandant: kein Bildschirm ruft den Server ohne Mandanten an, keiner zeigt einen technischen Fehler', async ({ page }) => {
  await konto(page)
  const abgelehnt: string[] = []
  page.on('response', (r) => r.url().includes('/v1/') && r.status() >= 400 && abgelehnt.push(`${r.status()} ${new URL(r.url()).pathname}`))
  const pfade = ROUTES.filter((r) => !r.includes(':') && !['/anmelden', '/registrieren', '/einrichtung', '/einladung', '/start', '/verbinden'].some((p) => r.startsWith(p)))
  for (const pfad of pfade) {
    await page.goto(`/#${pfad}`)
    await page.waitForLoadState('networkidle')
    // no refusal; the step "create your company" once per screen, never once per query or sheet
    expect(await page.getByRole('alert').allTextContents(), pfad).toEqual([])
    expect(await page.locator('main .naechster').count(), pfad).toBeLessThanOrEqual(1)
  }
  expect(abgelehnt).toEqual([])
  // the phone header names the missing Mandant in full
  await page.goto('/#/konto/du')
  const name = page.locator('.mtop .who .name')
  if (await name.isVisible()) expect(await name.evaluate((e) => e.scrollWidth <= e.clientWidth), await name.innerText()).toBe(true)
})
