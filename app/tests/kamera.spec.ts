// Guided capture with a camera (#239, ADR 0053): Chromium's fake camera, permission granted
// without a prompt; the live picture, a hint, the shutter takes a page.
import { test, expect, a11y, konto, keinQuerscrollen } from './hilfe'

test.use({ launchOptions: { args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] }, permissions: ['camera'] })

test('Aufnahme: Kamerabild mit Hinweis, Auslöser nimmt eine Seite auf', async ({ page, isMobile }) => {
  test.skip(!isMobile, 'the camera view is the phone layout')
  await konto(page, { mandant: 'Kamera Muster GmbH' })
  await page.goto('/#/startseite/scannen')
  await expect(page.getByLabel('Kamerabild')).toBeVisible()
  // A hint from the live picture replaces the static line within a moment.
  await expect(page.getByRole('status').filter({ hasText: /Näher ran|Etwas zurück|Zu dunkel|Blendlicht|Ruhig halten|Gut so/ })).toBeVisible()
  await expect(page.getByTestId('ohne-kamera')).toHaveCount(0)
  await page.getByRole('button', { name: 'Foto aufnehmen' }).click()
  await expect(page.getByRole('heading', { name: /^Beleg 1 · 1 Seite/ })).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
})
