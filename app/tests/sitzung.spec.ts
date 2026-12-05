// The session in the browser: only the instance's definite "no valid session" (401
// not_authenticated) leads to the sign-in; a 5xx, a proxy's page while the instance restarts or a
// network error leave the person signed in, and the app recovers once the instance answers.
import type { Route } from '@playwright/test'
import { test, expect, api } from './hilfe'

test('a 5xx, a proxy page and a network error do not sign out @desktop', async ({ page }) => {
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
    await page.waitForTimeout(1000)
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
