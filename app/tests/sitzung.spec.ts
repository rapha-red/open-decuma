// The session in the browser: only the instance's definite "no valid session" (401
// not_authenticated) leads to the sign-in; a 5xx, a proxy's page while the instance restarts or a
// network error leave the person signed in, and the app recovers once the instance answers.
import type { Route } from '@playwright/test'
import { test, expect, api, konto, faktorAn, totp } from './hilfe'
import { starte } from './instanz'

test('a 5xx, a proxy page and a network error do not sign out @desktop @smoke', async ({ page }) => {
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  await page.goto('/#/startseite')
  await expect(page.locator('#befehl')).toBeVisible()
  const ausfaelle: [string, (r: Route) => Promise<void>][] = [
    ['502 page of the proxy', (r) => r.fulfill({ status: 502, contentType: 'text/html', body: '<html><body>502 Bad Gateway</body></html>' })],
    ['500 of the instance', (r) => r.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ code: 'internal', detail: 'x' }) })],
    ['network error', (r) => r.abort('failed')],
  ]
  for (const [name, ausfall] of ausfaelle) {
    await page.route('**/v1/**', ausfall)
    await page.reload()
    await expect(page.getByRole('status').filter({ hasText: 'Verbindung wird wiederhergestellt' }), name).toBeVisible()
    expect(page.url(), name).not.toContain('/anmelden')
    await page.unroute('**/v1/**')
    // back once the instance answers, without signing in again
    await expect(page.locator('#befehl'), name).toBeVisible()
    expect(page.url(), name).toMatch(/#\/startseite$/)
  }
  // a definite answer still leads to the sign-in
  await api(page.request, 'commands', 'session.sign_out', {})
  await page.reload()
  await expect(page).toHaveURL(/#\/anmelden/)
})

// Step-up: an instance of its own, whose clock this test moves past the 15 minutes a code covers.
const eigene = test.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', '2026-03-02T09:00:00Z'])
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

eigene('a marked Command 16 minutes after the last code asks for a code, then goes on @desktop', async ({ page }) => {
  await konto(page, { mandant: 'Stufe GmbH' })
  const geheimnis = await faktorAn(page.request)
  expect((await page.request.put('/dev/clock', { data: { time: '2026-03-02T09:16:00Z' } })).status()).toBe(200)
  await page.goto('/#/konto/automatisierung/schnittstellen/schluessel/neu')
  await page.getByRole('dialog', { name: 'Schlüssel erstellen' }).getByLabel('Bezeichnung').fill('Agent')
  await page.getByRole('button', { name: 'Schlüssel erstellen' }).click()
  const stufe = page.getByRole('dialog', { name: 'Mit Code bestätigen' })
  await expect(stufe).toBeVisible()
  await stufe.getByLabel('Ziffer 1 von 6').fill('000000')
  await stufe.getByRole('button', { name: 'Bestätigen' }).click()
  await expect(stufe.getByRole('alert')).toBeVisible()
  await stufe.getByLabel('Ziffer 1 von 6').fill(totp(geheimnis, Date.parse('2026-03-02T09:16:00Z')))
  await stufe.getByRole('button', { name: 'Bestätigen' }).click()
  await expect(stufe).toBeHidden()
  await expect(page.getByTestId('geheimnis')).toContainText('dk.')
})

// Signed out in the app, a deep link opened in the same tab leads to the sign-in, not to an empty
// screen of the session that ended (the app's state of the session goes with it).
test('after Abmelden a deep link in the same tab shows the sign-in @desktop', async ({ page }) => {
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  await page.goto('/#/konto/du')
  await page.getByRole('button', { name: 'Abmelden' }).click()
  await expect(page).toHaveURL(/#\/anmelden/)
  await page.evaluate(() => (location.hash = '#/privat/est/kapital'))
  await expect(page).toHaveURL(/#\/anmelden/)
  await expect(page.getByRole('heading', { name: 'Anmelden', level: 1 })).toBeVisible()
  await expect(page.getByText('Leg dein Unternehmen an')).toHaveCount(0)
})
