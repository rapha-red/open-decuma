// Hosted edition (DECUMA_EDITION=gehostet) with registration closed: never the set-up hint or a server
// command of a self-hosted installation; the closed screen names a next step ("Schreib uns").
import { test as basis, expect, a11y } from './hilfe'
import { starte } from './instanz'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte([], { DECUMA_EDITION: 'gehostet', DECUMA_REGISTRIERUNG: 'geschlossen', DECUMA_LINK_IMPRESSUM: 'https://example.com/impressum' })
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

test('gehostet: Anmeldung ohne Einrichtungshinweis und Befehl, Registrierung geschlossen mit Kontakt', async ({ page }) => {
  // The case of production: no Account yet (`eingerichtet: false`), which on a self-hosted installation shows the hint.
  await page.route('**/v1/queries/installation.links', async (route) => {
    const res = await route.fetch()
    await route.fulfill({ response: res, json: { ...(await res.json()), eingerichtet: false } })
  })
  await page.goto('/#/anmelden')
  await expect(page.getByRole('heading', { name: 'Anmelden' })).toBeVisible()
  await expect(page.getByText('Konten legen wir im Moment nur auf Anfrage an.')).toBeVisible()
  await expect(page.getByText(/noch keinen Account|einrichtungslink|docker/)).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Zur Website' })).toHaveAttribute('href', 'https://decuma.de')
  await page.goto('/#/registrieren')
  await expect(page.getByRole('heading', { name: 'Registrierung ist geschlossen' })).toBeVisible()
  await expect(page.getByText('Schreib uns, dann melden wir uns bei dir.')).toBeVisible()
  await expect(page.getByRole('link', { name: 'Kontakt im Impressum' })).toBeVisible()
  await expect(page.getByText(/Installation|Inhaber|docker/)).toHaveCount(0)
  await a11y(page)
  // The set-up screens of a self-hosted installation do not exist here.
  await page.goto('/#/einrichtung')
  await expect(page).toHaveURL(/#\/anmelden$/)
})
