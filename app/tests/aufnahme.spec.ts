// Guided capture (#239, ADR 0053): the camera in the browser with hints, the upload without camera
// access, and a picture below the quality limits that is never read.
import { test, expect, a11y, konto, keinQuerscrollen, png, lesung } from './hilfe'

test('Aufnahme: ein unscharfes Foto: Bitte neu aufnehmen mit Grund, nicht gelesen, Trotzdem ablegen', async ({ page, isMobile }) => {
  await konto(page, { mandant: 'Aufnahme Muster GmbH' })
  const bild = png({ unscharf: true })
  await lesung(page.request, bild, { aussteller: { wert: 'Unscharf Muster AG', zustand: 'gelesen' } })
  await page.goto('/#/startseite/scannen')
  const datei = { name: 'unscharf.png', mimeType: 'image/png', buffer: bild }
  if (isMobile) await page.getByTestId('kamera').setInputFiles(datei)
  else await page.getByTestId('datei').setInputFiles(datei)
  await page.getByRole('button', { name: isMobile ? 'Fertig' : 'Fertig: 1 einreichen' }).click()
  const karte = page.getByRole('article').first()
  await expect(karte).toContainText('Bitte neu aufnehmen')
  await expect(karte).toContainText('Das Bild ist unscharf')
  await a11y(page)
  await keinQuerscrollen(page)
  await karte.getByRole('button', { name: 'Trotzdem ablegen' }).click()
  await expect(karte).toContainText('Der Beleg liegt im Eingang')
  // The reading fake was never asked for this file.
  const gelesen: unknown[] = await (await page.request.get('/dev/lesung')).json()
  expect(gelesen.filter((g) => JSON.stringify(g).includes('Unscharf Muster AG'))).toEqual([])
})

test('Aufnahme: ohne Kamerazugriff bietet das Telefon Kamera-App und Datei', async ({ page, isMobile }) => {
  test.skip(!isMobile, 'the camera view is the phone layout')
  await konto(page, { mandant: 'Ohne Kamera Muster GmbH' })
  await page.goto('/#/startseite/scannen')
  await expect(page.getByTestId('ohne-kamera')).toContainText('Ohne Zugriff auf die Kamera')
  await expect(page.getByRole('button', { name: 'Datei' })).toBeVisible()
  await page.getByTestId('kamera').setInputFiles({ name: 'seite.png', mimeType: 'image/png', buffer: png() })
  await expect(page.getByRole('heading', { name: /^Beleg 1 · 1 Seite/ })).toBeVisible()
  await a11y(page)
})

test.describe('mit Kamera', () => {
  // Chromium's fake camera, permission granted without a prompt.
  test.use({ launchOptions: { args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] }, permissions: ['camera'] })
  test('Aufnahme: Kamerabild mit Hinweis, Auslöser nimmt eine Seite auf', async ({ page, isMobile }) => {
    test.skip(!isMobile, 'the camera view is the phone layout')
    await konto(page, { mandant: 'Kamera Muster GmbH' })
    await page.goto('/#/startseite/scannen')
    await expect(page.getByLabel('Kamerabild')).toBeVisible()
    await expect(page.getByRole('status')).not.toBeEmpty()
    await expect(page.getByTestId('ohne-kamera')).toHaveCount(0)
    await page.getByRole('button', { name: 'Foto aufnehmen' }).click()
    await expect(page.getByRole('heading', { name: /^Beleg 1 · 1 Seite/ })).toBeVisible()
    await a11y(page)
    await keinQuerscrollen(page)
  })
})
