// API-Schlüssel through the CLI, export of the seeded Muster GmbH verified from the ZIP alone.
import { spawnSync } from 'node:child_process'
import { resolve } from 'node:path'
import { test, expect, a11y, api, konto, anmelden, faktorAn, PASSWORT } from './hilfe'
import { BIN } from './instanz'

const cli = (key: string, ...args: string[]) =>
  spawnSync(BIN, args, { env: { ...process.env, DECUMA_API_KEY: key, DECUMA_URL: process.env.DECUMA_TEST_URL }, encoding: 'utf8' })

test('API-Schlüssel: auf dem Screen erstellt, ruft über die CLI eine Query, einmal gezeigt, widerrufen abgelehnt', async ({ page }) => {
  await konto(page, { mandant: 'Muster GmbH' })
  await faktorAn(page.request)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel')
  await expect(page.getByRole('heading', { name: 'Noch kein API-Schlüssel' })).toBeVisible()
  await a11y(page)
  await page.getByRole('link', { name: 'Schlüssel erstellen' }).first().click()
  const sheet = page.getByRole('dialog', { name: 'Schlüssel erstellen' })
  await sheet.getByLabel('Bezeichnung').fill('Eigener Agent')
  await sheet.getByLabel('Buchen').check()
  await a11y(page)
  await page.getByRole('button', { name: 'Schlüssel erstellen' }).click()
  const geheimnis = (await page.getByTestId('geheimnis').innerText()).trim()
  expect(geheimnis).toMatch(/^dk\./)
  await a11y(page)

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
  const nein = cli(geheimnis, 'mandant.get')
  expect(nein.status).toBe(4)
})

test('Export der Muster GmbH: der ZIP wird aus sich selbst geprüft', async ({ page }) => {
  await anmelden(page, 'erika.muster@example.com', 'muster-passwort-2026')
  await expect(page).toHaveURL(/#\/startseite/)
  await page.goto('/#/konto/unternehmen/daten')
  await page.getByRole('button', { name: 'Export erstellen' }).click()
  await a11y(page)
  const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('button', { name: 'Herunterladen' }).click()])
  const zip = (await download.path())!
  const r = spawnSync('python3', [resolve(import.meta.dirname, '../../scripts/verify_export.py'), zip], { encoding: 'utf8' })
  expect(r.status, r.stdout + r.stderr).toBe(0)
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

test('Ein Unternehmen: CLI und MCP und der Verbinden-Schirm sagen nie „Mandant“ (D-290)', async ({ page }) => {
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
  await expect(form.getByTestId('klasse-nie')).toHaveText('Nie für eine verbundene App: Meldungen übermittelst du selbst oder ein API-Schlüssel, den du dafür anlegst.')
})
