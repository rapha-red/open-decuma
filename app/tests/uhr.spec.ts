// The app's today is the instance's (ctx.today), never the browser's: an instance whose clock
// stands at 15 February 2027 while the browser lives in another year opens the year-end of 2026
// and defaults its dates to that day (UI check train 12). Every test runs at 390 and 1280 px.
import { test as basis, expect, api } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-02-15T10:00:00Z'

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

test('Heute kommt von der Instanz, nicht vom Browser @desktop', async ({ page }) => {
  // The browser's day is deliberately another year.
  await page.clock.setFixedTime(new Date('2025-06-01T10:00:00Z'))
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  await page.goto('/#/steuern/jahresabschluss')
  await expect(page).toHaveURL(/#\/steuern\/jahresabschluss\/2026$/)
  await expect(page.getByRole('heading', { level: 1 })).toContainText('2026')
})
