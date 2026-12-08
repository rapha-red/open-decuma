// API-Schlüssel through the CLI, export of the seeded Muster GmbH verified from the ZIP alone.
import { spawnSync } from 'node:child_process'
import { test, expect, a11y, api, keinQuerscrollen, konto, anmelden, faktorAn, PASSWORT } from './hilfe'
import { BIN } from './instanz'

const cli = (key: string, ...args: string[]) =>
  spawnSync(BIN, args, { env: { ...process.env, DECUMA_API_KEY: key, DECUMA_URL: process.env.DECUMA_TEST_URL }, encoding: 'utf8' })

// A revoked key refused: zugang.rs api_schluessel_stays_inside_its_classes_and_dies_with_expiry_or_revocation.
test('API-Schlüssel: auf dem Screen erstellt, ruft über die CLI eine Query, einmal gezeigt, widerrufen', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  await konto(page, { mandant: 'Muster GmbH' })
  await faktorAn(page.request)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel')
  await expect(page.getByRole('heading', { name: 'Noch kein API-Schlüssel' })).toBeVisible()
  await a11y(page)
  await page.getByRole('link', { name: 'Schlüssel erstellen' }).first().click()
  const sheet = page.getByRole('dialog', { name: 'Schlüssel erstellen' })
  await sheet.getByLabel('Bezeichnung').fill('Eigener Agent')
  // Least privilege: booking only, every class said in words, with an expiry; more is marked.
  await expect(sheet.getByRole('checkbox', { checked: true })).toHaveCount(1)
  await expect(sheet.getByRole('checkbox', { name: 'Buchen' })).toBeChecked()
  await expect(sheet.getByRole('checkbox', { name: 'Verwaltung' })).toHaveAccessibleDescription(/wohin Geld gezahlt wird/)
  const bis = sheet.getByLabel('Gültig bis')
  const vorschlag = await bis.inputValue()
  expect(vorschlag).toMatch(/^\d{4}-\d{2}-\d{2}$/)
  await expect(sheet.getByTestId('breit')).toHaveCount(0)
  await bis.fill('')
  await expect(sheet.getByTestId('breit')).toContainText('Unbegrenzt')
  for (const c of await sheet.getByRole('checkbox').all()) await c.check()
  await expect(sheet.getByTestId('breit')).toContainText('Alle Freigabeklassen, Unbegrenzt')
  for (const n of ['Meldungen übermitteln', 'Zahlung', 'Kommunikation nach außen', 'Sammelkorrektur', 'Einreichung', 'Verwaltung']) await sheet.getByRole('checkbox', { name: n, exact: true }).uncheck()
  await bis.fill(vorschlag)
  await a11y(page)
  await page.getByRole('button', { name: 'Schlüssel erstellen' }).click()
  const geheimnis = (await page.getByTestId('geheimnis').innerText()).trim()
  expect(geheimnis).toMatch(/^dk\./)
  await a11y(page)
  // The MCP configuration carries a placeholder until the person copies the key.
  await expect(page.getByTestId('mcp-config')).not.toContainText(geheimnis)
  await page.getByRole('button', { name: 'Kopieren', exact: true }).click()
  await expect(page.getByTestId('mcp-config')).toContainText(geheimnis)

  const ok = cli(geheimnis, 'mandant.get')
  expect(ok.status, ok.stderr).toBe(0)
  expect(ok.stdout).toContain('Muster GmbH')

  // Not shown a second time: neither after "Fertig" nor on the reopened sheet.
  await page.getByRole('link', { name: 'Fertig' }).click()
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel/neu')
  await page.reload()
  expect(await page.locator('body').innerText()).not.toContain(geheimnis)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel')

  await page.getByRole('button', { name: 'Widerrufen Eigener Agent' }).click()
  const dialog = page.getByRole('dialog', { name: 'Schlüssel Eigener Agent widerrufen?' })
  await a11y(page)
  await dialog.getByRole('button', { name: 'Widerrufen' }).click()
  await expect(page.getByRole('table', { name: 'API-Schlüssel' })).toContainText('widerrufen')
})

// The ZIP verified from its files alone: zugang.rs export_of_the_seeded_mandant_has_every_table_and_verifies_from_the_files_alone.
test('Schnittstellen: Konto führt über Automatisierung hin, Agent verbinden Schritt für Schritt, die Liste zeigt Rechte und markiert weitreichende Schlüssel', async ({ page, isMobile }) => {
  const { mandant } = await konto(page, { mandant: 'Agent Muster GmbH' })
  await page.goto('/#/startseite/erledigen')
  await expect(page.getByRole('link', { name: 'Agent verbinden' })).toBeVisible()
  await page.goto('/#/konto/unternehmen')
  await page.getByRole('navigation', { name: 'Konto' }).getByRole('link', { name: 'Automatisierung' }).click()
  await expect(page.getByRole('navigation', { name: 'Konto' }).getByRole('link', { name: 'Automatisierung' })).toHaveAttribute('aria-current', 'page')
  await page.getByRole('main').getByRole('link', { name: 'Agent verbinden' }).last().click()
  const schritte = page.getByRole('list', { name: 'Agent verbinden' }).getByRole('listitem')
  await expect(schritte).toContainText([/Agent Muster GmbH/, /fehlt noch/, /fehlt noch/])
  await expect(page.locator('code.config')).toContainText('<API-Schlüssel>')
  await a11y(page)
  await keinQuerscrollen(page)

  await faktorAn(page.request)
  const alle = ['ledger_write', 'filing', 'money', 'external_communication', 'bulk_correction', 'submission', 'administration', 'decision']
  const h = { 'Decuma-Mandant': mandant! }
  expect((await api(page.request, 'commands', 'api_key.create', { name: 'Breit', approval_classes: alle }, h)).status).toBe(200)
  expect((await api(page.request, 'commands', 'api_key.create', { name: 'Schmal', approval_classes: ['ledger_write'], valid_until: '2099-01-01T00:00:00Z' }, h)).status).toBe(200)
  await page.reload()
  await expect(schritte).toContainText([/Agent Muster GmbH/, /eingerichtet/, /Breit|Schmal/])
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel')
  const zeile = (n: string) => page.getByRole('row').filter({ hasText: n })
  await expect(zeile('Breit').locator('.klassen > li')).toHaveCount(8)
  await expect(zeile('Breit').locator('.status.attn')).toHaveText(['Alle Freigabeklassen', 'Unbegrenzt'])
  await expect(zeile('Schmal').locator('.status.attn')).toHaveCount(0)
  // the primary action stands above the list
  const knopf = (await page.getByRole('link', { name: 'Schlüssel erstellen' }).boundingBox())!
  expect(knopf.y).toBeLessThan((await zeile('Breit').boundingBox())!.y)
  if (!isMobile) expect(knopf.x).toBeGreaterThan(page.viewportSize()!.width / 2)
  await a11y(page)
  await keinQuerscrollen(page)
})

// D-426 (10): three Konto groups; Team und Zugriffe is a section of Unternehmen, Bank a tab of the Schnittstellen.
test('Konto: alte Adressen landen am neuen Ort mit ihrer Query, #/konto/team zeigt den Abschnitt unter Unternehmen @desktop', async ({ page }) => {
  await konto(page, { mandant: 'Umzug Muster GmbH' })
  const gruppen = page.getByRole('navigation', { name: 'Konto' })
  await page.goto('/#/konto/unternehmen/bank/verbinden?von=/konto/du')
  await expect(page).toHaveURL(/#\/konto\/automatisierung\/schnittstellen\/bankkonto\/verbinden\?von=%2Fkonto%2Fdu$/)
  await page.goto('/#/konto/unternehmen/bank')
  await expect(page).toHaveURL(/#\/konto\/automatisierung\/schnittstellen\/bankkonto$/)
  await expect(page.getByRole('navigation', { name: 'Schnittstellen' }).getByRole('link', { name: 'Bankkonto' })).toHaveAttribute('aria-current', 'page')
  await expect(gruppen.getByRole('link')).toHaveText(['Unternehmen', 'Automatisierung', 'Du'])
  await page.goto('/#/konto/team')
  await expect(gruppen.getByRole('link', { name: 'Unternehmen' })).toHaveAttribute('aria-current', 'page')
  await expect(page.getByRole('heading', { name: 'Team und Zugriffe' })).toBeInViewport()
  await expect(page.getByRole('table', { name: 'Team und Zugriffe' })).toContainText('Inhaber')
})

test('Export der Muster GmbH: erstellen, herunterladen, der Löschdialog nennt ihn', async ({ page }) => {
  await anmelden(page, 'erika.muster@example.com', 'muster-passwort-2026')
  await expect(page).toHaveURL(/#\/startseite/)
  await page.goto('/#/konto/unternehmen/daten')
  await page.getByRole('button', { name: 'Export erstellen' }).click()
  await a11y(page)
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('button', { name: 'Herunterladen' }).click()])
  expect(download.suggestedFilename()).toMatch(/\.zip$/)
  // With an export of today the deletion dialog says so.
  await page.getByRole('button', { name: 'Unternehmen löschen' }).click()
  await expect(page.getByRole('dialog', { name: /löschen\?$/ })).toContainText('Dein Export liegt bereit.')
})

test('Account löschen bleibt ohne Unternehmen erreichbar: Konto > Du', async ({ page }) => {
  const { email } = await konto(page)
  await faktorAn(page.request)
  await page.goto('/#/konto/du')
  await page.getByRole('link', { name: 'Account löschen' }).click()
  const sheet = page.getByRole('dialog', { name: 'Account löschen' })
  await expect(sheet).toContainText('Zu deinem Account gehört kein Unternehmen mehr.')
  await sheet.getByRole('button', { name: 'Account löschen' }).click()
  const frage = page.getByRole('dialog', { name: 'Deinen Account löschen?' })
  await frage.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await frage.getByRole('button', { name: 'Account löschen' }).click()
  await expect(page).toHaveURL(/#\/anmelden/)
  expect((await api(page.request, 'commands', 'session.sign_in', { email, password: PASSWORT })).status).not.toBe(200)
})

test('Ein Unternehmen: CLI und MCP und der Verbinden-Schirm sagen nie „Mandant“', async ({ page }) => {
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), mcp: 'oauth' } })
  })
  await page.route('**/v1/queries/oauth.request', (r) =>
    r.fulfill({ json: { client_id: 'c-1', client_name: 'Beispiel-App', client_host: null, redirect_host: 'example.com', nur_lokal: false, requested: [], ablehnen: 'https://example.com/nein' } }),
  )
  await konto(page, { mandant: 'Einzel Muster GmbH' })
  await page.goto('/#/konto/automatisierung/schnittstellen/cli')
  await expect(page.getByRole('button', { name: 'Kopieren MCP-Adresse' })).toBeVisible()
  await expect(page.locator('main')).not.toContainText('Mandant')
  // no tab is cut at the edge, on a phone too (the row wraps when it does not fit)
  for (const nav of ['Konto', 'Schnittstellen'])
    for (const a of await page.getByRole('navigation', { name: nav }).getByRole('link').all()) {
      const b = (await a.boundingBox())!
      expect(b.x >= 0 && b.x + b.width <= page.viewportSize()!.width, `${nav}: ${await a.innerText()}`).toBe(true)
    }
  await page.goto('/#/verbinden?client_id=c-1&redirect_uri=https://example.com/cb&state=s&code_challenge=x&code_challenge_method=S256&response_type=code')
  await expect(page.getByRole('heading', { name: 'Beispiel-App mit Decuma verbinden' })).toBeVisible()
  await expect(page.getByTestId('v-mandant')).toHaveText('Einzel Muster GmbH')
  await expect(page.locator('main')).not.toContainText('Mandant')
})

test('Freigabeklassen: der Schlüssel und die Zustimmung einer App zeigen dieselbe Liste; Meldungen übermittelt eine App nie, mit Grund', async ({ page }) => {
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), mcp: 'oauth' } })
  })
  // what an app asks for without a scope: every class it can get (the server's list without filing)
  await page.route('**/v1/queries/oauth.request', (r) =>
    r.fulfill({ json: { client_id: 'c-1', client_name: 'Beispiel-App', client_host: null, redirect_host: 'example.com', nur_lokal: false, requested: ['ledger_write', 'money', 'external_communication', 'bulk_correction', 'submission', 'administration'], ablehnen: 'https://example.com/nein' } }),
  )
  await konto(page, { mandant: 'Klassen Muster GmbH' })
  const namen = async (feld: import('@playwright/test').Locator) => (await feld.locator('label.check:has(input[type=checkbox])').allInnerTexts()).map((x) => x.split('\n')[0].trim())
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel/neu')
  const dialog = page.getByRole('dialog', { name: 'Schlüssel erstellen' })
  await expect(dialog.getByLabel('Buchen')).toBeVisible()
  const schluessel = await namen(dialog)
  await page.goto('/#/verbinden?client_id=c-1&redirect_uri=https://example.com/cb&state=s&code_challenge=x&code_challenge_method=S256&response_type=code')
  await page.getByLabel('Lesen und selbst handeln bei').check()
  const form = page.locator('#verbinden-form')
  await expect(form.getByLabel('Buchen')).toBeVisible()
  expect(await namen(form)).toEqual(schluessel)
  await expect(form.getByRole('checkbox', { name: /Meldungen übermitteln/ })).toBeDisabled()
  await expect(form.getByRole('checkbox', { name: /Für die Person entscheiden/ })).toBeDisabled()
  await expect(form.getByTestId('klasse-nie')).toHaveText([
    'Nie für eine verbundene App: Meldungen übermittelst du selbst oder ein API-Schlüssel, den du dafür anlegst.',
    'Nie für eine verbundene App: für dich entscheidet nur ein API-Schlüssel, den du dafür anlegst.',
  ])
})
