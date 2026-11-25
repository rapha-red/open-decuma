// API-Schlüssel through the CLI, export of the seeded Muster GmbH verified from the ZIP alone.
import { spawnSync } from 'node:child_process'
import { resolve } from 'node:path'
import { test, expect, a11y, konto, anmelden, faktorAn } from './hilfe'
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

  const ok = cli(geheimnis, 'mandant.lesen')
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
  const nein = cli(geheimnis, 'mandant.lesen')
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
