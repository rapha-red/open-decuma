// Mandant: Privat with two Personen, questionnaire and readiness, switcher, table, flags, deletion.
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { test, expect, a11y, api, konto, anmelden, keinQuerscrollen, faktorAn, link, neueAdresse, PASSWORT } from './hilfe'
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

  // The household's Startseite without an extension: the panel of its Einkommensteuererklärung with what is missing.
  await expect(page.getByRole('heading', { name: 'Deine Erklärung 2025' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Personen' })).toHaveAttribute('href', '#/privat/est/personen')
  await expect(page.getByRole('link', { name: 'Angaben prüfen' })).toBeVisible()
  await expect(page.getByText(/chat/i)).toHaveCount(0)
  await a11y(page)
  // No route and no Command for the chat.
  expect(ROUTES.filter((r) => /chat/i.test(r))).toEqual([])
  const openapi = JSON.parse(readFileSync(resolve(import.meta.dirname, '../../openapi/openapi.json'), 'utf8'))
  expect(Object.keys(openapi.paths).filter((p) => /chat/i.test(p))).toEqual([])
})

// "Mandant" stays the term of the API; the app says what the answer to "Wofür nutzt du Decuma?" says.
test('Nutzung: der Nächste Schritt ohne Mandant spricht je nach Antwort von Unternehmen, Haushalt oder Mandant; mit einem Mandanten heißt der Umschalter Unternehmen, mit zwei Mandant', async ({ page, isMobile }) => {
  await konto(page)
  for (const [nutzung, satz, knopf] of [
    ['unternehmen', 'Leg dein Unternehmen an.', 'Unternehmen anlegen'],
    ['haushalt', 'Leg deinen Haushalt an.', 'Haushalt anlegen'],
    ['mehrere', 'Leg deinen Mandanten an.', 'Mandant anlegen'],
  ] as const) {
    await api(page.request, 'commands', 'account.set_usage', { usage: nutzung })
    await page.goto('/#/konto/unternehmen')
    await page.reload()
    await expect(page.locator('.naechster')).toContainText(satz)
    await expect(page.locator('.naechster').getByRole('link', { name: knopf })).toBeVisible()
  }
  await api(page.request, 'commands', 'account.set_usage', { usage: 'unternehmen' })
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Erste Muster GmbH', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  const seite = isMobile ? '/#/mehr' : '/#/startseite' // on the phone the switcher sits on Mehr
  // load the new Mandant first: the app without one leads every screen to the onboarding
  await page.reload()
  await page.goto(seite)
  await expect(page.getByRole('button', { name: /^Unternehmen: / })).toBeVisible()
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Zweite Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.reload()
  await expect(page.getByRole('button', { name: /^Mandant: / })).toBeVisible()
})

// The shell's navigation follows what the onboarding created: a natürliche Person with a Betrieb
// (Freiberufler, Gewerbe) keeps books like a company; only a household without one gets the private part.
// A Selbstständige confirms the proposed Einnahmenüberschussrechnung (the Gewinnermittlung each
// Rechtsform gets: zugang.rs). The GmbH path is zugang.spec's first path; UG and Gewerbe take the
// same screens as GmbH and Freiberufler.
const BUECHER = ['Startseite', 'Eingang', 'Einnahmen', 'Ausgaben', 'Steuern', 'Belege', 'Auswertungen', 'Lohn']
for (const [pfad, art, form, desktop, phone] of [
  ['Freiberufler', /^Selbstständig/, 'Freiberuflich', BUECHER, ['Startseite', 'Eingang', '', 'Steuern', 'Mehr']],
  ['Haushalt', null, null, ['Startseite', 'Belege', 'Erklärung'], ['Startseite', 'Belege', '', 'Erklärung', 'Mehr']],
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
      if (selbst) {
        // A freier Beruf: the Wohnsitzfinanzamt is proposed and confirmed (#219).
        await page.getByLabel('Finanzamt an deinem Wohnsitz').fill('Finanzamt Musterstadt')
        await page.getByRole('button', { name: 'Vorschlag ansehen' }).click()
        await expect(page.getByTestId('fa-vorschlag')).toContainText('Finanzamt Musterstadt')
        await page.getByRole('button', { name: 'Übernehmen' }).click()
      }
    }
    await page.getByRole('button', { name: art ? 'Unternehmen anlegen' : 'Haushalt anlegen' }).click()
    await page.getByRole('link', { name: 'In die App' }).click()
    const links = page.locator(isMobile ? 'nav.mbar a' : 'nav.side ul a')
    await expect(links).toHaveCount((isMobile ? phone : desktop).length)
    expect((await links.allInnerTexts()).map((x) => x.trim())).toEqual(isMobile ? phone : desktop)
  })
}

test('Haushalt mit Betrieb: bleibt bei der privaten Navigation und nennt den Betrieb auf der Startseite', async ({ page, isMobile }) => {
  await konto(page)
  const r = page.request
  const m = (await api(r, 'commands', 'mandant.create', { display_name: 'Erika Muster', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Erika', last_name: 'Muster' }], haushalt: true })).body
  expect((await api(r, 'commands', 'betrieb.create', { name: 'Muster Fotografie', person_id: m.persons[0], taetigkeitsart: 'freiberuflich' }, { 'Decuma-Mandant': m.mandant_id })).status).toBe(200)
  await page.goto('/#/startseite')
  await expect(page.getByTestId('hh-betriebe')).toContainText('Muster Fotografie')
  const links = page.locator(isMobile ? 'nav.mbar a' : 'nav.side ul a')
  expect((await links.allInnerTexts()).map((x) => x.trim())).toEqual(isMobile ? ['Startseite', 'Belege', '', 'Erklärung', 'Mehr'] : ['Startseite', 'Belege', 'Erklärung'])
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

test('Zwei Mandanten: der Umschalter wechselt die Karte, keine Anfrage trägt danach die andere Id @smoke', async ({ page, isMobile }) => {
  const { mandant: erster } = await konto(page, { mandant: 'Erste Muster GmbH' })
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Zweite Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('/#/konto/unternehmen')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id!), erster)
  await page.reload()
  await expect(page.locator('.card-name')).toHaveText('Erste Muster GmbH')
  const nachher: string[] = []
  let gewechselt = false
  page.on('request', (r) => gewechselt && nachher.push(r.headers()['decuma-mandant'] ?? ''))
  // The phone has the picker on Mehr; the desktop in the sidebar.
  if (isMobile) await page.goto('/#/mehr')
  await page.getByRole('button', { name: /^Mandant: / }).click()
  await page.getByRole('option', { name: 'Zweite Muster UG' }).click()
  if (isMobile) await page.goto('/#/konto/unternehmen')
  await expect(page.locator('.card-name')).toHaveText('Zweite Muster UG')
  await a11y(page)
  // Recorded from here on: requests still in flight from before the switch carried the old id.
  gewechselt = true

  await page.goto('/#/konto/unternehmen/mandanten')
  await expect(page.getByRole('table', { name: 'Mandanten' })).toContainText('Erste Muster GmbH')
  expect(nachher.length).toBeGreaterThan(0)
  expect(nachher.filter((h) => h === erster)).toEqual([])
  await a11y(page)
})

test('Mandant-Auswahl: der Kunde aus Alle Mandanten gruppiert, das Feld filtert nach Name, Kunde und Art, die Tastatur allein wechselt (#63)', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Muster Handel GmbH' })
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Beispiel Bau GmbH', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Erika Muster', mandantenart: 'natuerliche_person', persons: [{ first_name: 'Erika', last_name: 'Muster' }], haushalt: true })
  // the Inhaber sets the Kunde on the row menu of Alle Mandanten
  await page.goto('/#/kanzlei')
  await page.reload()
  await page.getByRole('button', { name: 'Weitere Aktionen für Beispiel Bau GmbH' }).click()
  await page.getByRole('menuitem', { name: 'Kunde festlegen' }).click()
  const dialog = page.getByRole('dialog', { name: 'Kunde von Beispiel Bau GmbH' })
  await dialog.getByLabel('Kunde', { exact: true }).fill('Familie Beispiel')
  await dialog.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByRole('row', { name: /Beispiel Bau GmbH/ })).toContainText('Familie Beispiel')

  if (isMobile) await page.goto('/#/mehr')
  const knopf = page.getByRole('button', { name: /^Mandant: / })
  const liste = page.getByRole('listbox', { name: 'Mandant' })
  await knopf.focus()
  await page.keyboard.press('Enter')
  await expect(page.getByRole('combobox', { name: 'Name, Kunde oder Art suchen' })).toBeFocused()
  await page.keyboard.type('haushalt')
  await expect(liste.getByRole('option')).toHaveText(['Erika Muster'])
  await page.keyboard.press('Escape')
  await expect(liste).toHaveCount(0)
  await expect(knopf).toBeFocused()
  // Kunden in order, those without one last; arrow keys move, Enter switches
  await page.keyboard.press('Enter')
  await page.keyboard.type('gmbh')
  await expect(liste).toContainText('Familie Beispiel')
  await expect(liste.getByRole('option')).toHaveText(['Beispiel Bau GmbH', 'Muster Handel GmbH'])
  await a11y(page)
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('ArrowUp')
  await page.keyboard.press('Enter')
  await expect(liste).toHaveCount(0)
  await expect(knopf).toContainText('Beispiel Bau GmbH')
})

test('Alle Mandanten: mit einem Mandanten die Startseite und kein Eintrag, mit zweien nach der Anmeldung Alle Mandanten, die Suche filtert (#62)', async ({ page, isMobile }) => {
  const { email } = await konto(page, { mandant: 'Muster Handel GmbH' })
  await page.context().clearCookies()
  await anmelden(page, email)
  await expect(page).toHaveURL(/#\/startseite$/)
  if (isMobile) await page.goto('/#/mehr')
  await expect(page.getByRole('link', { name: 'Alle Mandanten' })).toHaveCount(0)

  await api(page.request, 'commands', 'mandant.create', { display_name: 'Beispiel Bau GmbH', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.context().clearCookies()
  await anmelden(page, email)
  await expect(page).toHaveURL(/#\/kanzlei$/)
  await expect(page.getByRole('heading', { name: 'Alle Mandanten' })).toBeVisible()
  await expect(page.getByRole('row', { name: /Muster Handel GmbH/ })).toContainText('Unternehmen')
  await page.getByRole('searchbox', { name: 'Alle Mandanten durchsuchen' }).fill('bau')
  await expect(page.getByRole('row', { name: /Beispiel Bau GmbH/ })).toHaveCount(1)
  await expect(page.getByRole('row', { name: /Muster Handel GmbH/ })).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  // The entry comes first: in the sidebar, on the phone in Mehr.
  if (isMobile) await page.goto('/#/mehr')
  const erster = page.locator(isMobile ? '.mehr-liste a' : 'nav.side ul a').first()
  await expect(erster).toContainText('Alle Mandanten')
})

test('Tabelle: Sortierung, Textfilter und Seite in der URL, CSV mit dem Filter, Liste am Telefon', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Alpha Muster GmbH' })
  for (const n of ['Beta Muster UG', 'Gamma Muster GmbH']) await api(page.request, 'commands', 'mandant.create', { display_name: n, mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('/#/konto/unternehmen/mandanten?sort=-display_name&q=GmbH')
  const tabelle = page.getByRole('table', { name: 'Mandanten' })
  await expect(tabelle.locator('tbody tr')).toHaveCount(2)
  await expect(tabelle.locator('tbody tr').first()).toContainText('Gamma')
  await page.reload()
  await expect(tabelle.locator('tbody tr')).toHaveCount(2)
  await expect(tabelle.locator('tbody tr').first()).toContainText('Gamma')
  await expect(page.getByText('2 von 3')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)

  // The CSV carries the filter of the URL; that it holds exactly the filtered rows: zugang.rs
  // list_queries_share_one_schema_and_export_exactly_the_filtered_rows.
  await page.getByRole('button', { name: 'Exportieren' }).click()
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('button', { name: 'CSV' }).click()])
  expect(readFileSync((await download.path())!, 'utf8')).not.toContain('Beta Muster UG')

  if (isMobile) {
    // A list of two-line rows: the head is hidden and no row is wider than the screen.
    await expect(tabelle.locator('thead')).toBeHidden()
    await keinQuerscrollen(page)
  }

  // The list of API-Schlüssel uses the same table, without export menu.
  const alpha = (await api(page.request, 'queries', 'mandant.list')).body.rows.find((m: { display_name: string }) => m.display_name === 'Alpha Muster GmbH').mandant_id
  await faktorAn(page.request)
  for (const n of ['Shop', 'Zeiterfassung']) await api(page.request, 'commands', 'api_key.create', { name: n, approval_classes: [] }, { 'Decuma-Mandant': alpha })
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id), alpha)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel?q=Shop')
  await page.reload()
  const schluessel = page.getByRole('table', { name: 'API-Schlüssel' })
  await expect(schluessel.locator('tbody tr')).toHaveCount(1)
  await expect(page.getByRole('button', { name: 'Exportieren' })).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Feature-Flag: ohne eric fehlt die Zeile samt Text, mit eric ist sie da @desktop', async ({ page }) => {
  const zeile = S['flag.eric.wert'].de
  await konto(page, { mandant: 'Muster GmbH' })
  await page.goto('/#/konto/unternehmen')
  await expect(page.locator('.card-name')).toBeVisible()
  expect(await page.locator('body').innerText()).not.toContain(zeile)
  await expect(page.locator('[data-flag="eric"]')).toHaveCount(0)

  // The flag on, as the installation reports it (installation.flags, access.flags); that the
  // registry hides a Command whose flag is off is surfaces.rs.
  for (const q of ['installation.flags', 'access.flags']) {
    await page.route(`**/v1/queries/${q}`, async (route) => {
      const res = await route.fetch()
      const flags: { name: string; on: boolean }[] = await res.json()
      await route.fulfill({ response: res, json: flags.map((f) => (f.name === 'eric' ? { ...f, on: true } : f)) })
    })
  }
  await page.reload()
  await expect(page.locator('[data-flag="eric"]')).toContainText(zeile)
  await a11y(page)
})

test('Löschen: der Dialog nennt den Mandanten, lehnt ein falsches Passwort ab, danach fehlt er im Umschalter', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Bleibt Muster GmbH' })
  await faktorAn(page.request)
  const zweiter = (await api(page.request, 'commands', 'mandant.create', { display_name: 'Weg Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })).body.mandant_id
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
  } else {
    await page.locator('#mandant-side').click()
    await expect(page.getByRole('option', { name: 'Bleibt Muster GmbH' })).toBeVisible()
    await expect(page.getByRole('option', { name: 'Weg Muster UG' })).toHaveCount(0)
  }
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

test('Onboarding ist Pflicht: ohne Mandant oder ohne Namen führt jede Seite dorthin, ohne Ausweg', async ({ page }) => {
  // Without a Mandant: every screen leads to the interview, and it offers no way to leave or skip.
  await konto(page)
  for (const ziel of ['/#/startseite', '/#/einnahmen']) {
    await page.goto(ziel)
    await expect(page).toHaveURL(/#\/start$/)
  }
  await expect(page.getByRole('heading', { name: 'Wofür nutzt du Decuma?' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Später' })).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Überspringen' })).toHaveCount(0)
  // the invitation and the return from a bank are reached before the onboarding (no loop)
  for (const offen of ['/#/einladung', '/#/bank/callback']) {
    await page.goto(offen)
    await expect(page).not.toHaveURL(/#\/start$/)
  }

  // A Mandant but no name (an Account from before the name was asked): the name only, no new Mandant.
  await page.context().clearCookies()
  const email = neueAdresse()
  const r = page.request
  await api(r, 'commands', 'account.register', { email, password: PASSWORT })
  await api(r, 'commands', 'account.confirm_email', { token: new URL((await link(r, email)).replace('/#/', '/')).searchParams.get('token') })
  await api(r, 'commands', 'session.sign_in', { email, password: PASSWORT })
  await api(r, 'commands', 'mandant.create', { display_name: 'Muster GmbH', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('about:blank')
  await page.goto('/#/startseite')
  await expect(page).toHaveURL(/#\/start$/)
  await expect(page.getByRole('heading', { name: 'Wie heißt du?' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Später' })).toHaveCount(0)
  await page.getByLabel('Vorname', { exact: true }).fill('Erika')
  await page.getByLabel('Nachname', { exact: true }).fill('Muster')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page.getByRole('heading', { name: /^Guten (Morgen|Tag|Abend), Erika$/ })).toBeVisible()
  expect((await api(r, 'queries', 'mandant.list')).body.total).toBe(1)
})

// The Mandant's context (master_data.set context): optional in the onboarding, read back and
// edited in Konto > Unternehmen; agents read it with mandant.get.
test('Kontext: im Onboarding optional eingegeben, in Konto > Unternehmen zu sehen und zu ändern', async ({ page }) => {
  await konto(page)
  await page.goto('/#/start')
  await page.getByRole('button', { name: 'Für mein Unternehmen' }).click()
  await page.getByRole('button', { name: /^Unternehmen/ }).click()
  await page.getByRole('button', { name: 'GmbH', exact: true }).click()
  await page.getByLabel('Vorname').fill('Erika')
  await page.getByLabel('Nachname').fill('Muster')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByLabel('Name des Unternehmens').fill('Muster GmbH')
  const kontext = page.getByLabel(/^Worum geht es bei diesem Unternehmen\?/)
  await expect(page.getByText('(optional)')).toBeVisible()
  await kontext.fill('Onlinehandel mit Werkzeug. Lieferanten: Großhändler.')
  await keinQuerscrollen(page)
  await a11y(page)
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByRole('button', { name: 'Ja', exact: true }).click()
  await page.getByRole('button', { name: /^Jedes Quartal/ }).click()
  await page.getByRole('button', { name: 'Unternehmen anlegen' }).click()
  await page.getByRole('link', { name: 'In die App' }).click()

  await page.goto('/#/konto/unternehmen/firma')
  await expect(kontext).toHaveValue('Onlinehandel mit Werkzeug. Lieferanten: Großhändler.')
  // The counter shows only near the limit; the field stops at 1000 characters.
  await expect(page.getByText('/ 1000')).toHaveCount(0)
  await kontext.fill('Beratung für Handwerksbetriebe. ' + 'x'.repeat(1000))
  await expect(page.getByText('1000 / 1000')).toBeVisible()
  await keinQuerscrollen(page)
  await a11y(page)
  await kontext.fill('Beratung für Handwerksbetriebe.')
  await page.getByRole('button', { name: 'Speichern' }).click()
  await expect(page).toHaveURL(/#\/konto\/unternehmen$/)
  const m = await api(page.request, 'queries', 'mandant.get', {}, { 'Decuma-Mandant': await page.evaluate(() => localStorage.getItem('decuma.mandant') ?? '') })
  expect(m.body.context).toBe('Beratung für Handwerksbetriebe.')
})
