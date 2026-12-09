// The Startseite (#34): top line, greeting, composer with quick actions and "+" menu, task cards in the
// setup state (a new company) and in the recurring state (the seeded company). Each runs at 1280 px and,
// with PW_PHONE=1, at 390 px; SCREENSHOT_DIR keeps a screenshot of each state.
import type { Page } from '@playwright/test'
import { test, expect, a11y, api, konto, keinQuerscrollen } from './hilfe'

async function bild(page: Page, zustand: string) {
  const dir = process.env.SCREENSHOT_DIR ?? test.info().outputDir
  await page.screenshot({ path: `${dir}/startseite-${zustand}-${page.viewportSize()!.width}.png`, fullPage: true })
}

test('Startseite in der Einrichtung: Kopfzeile, Gruß, Composer mit Schnellaktionen und Plus-Menü, drei Karten der Einrichtung', async ({ page }) => {
  await konto(page, { mandant: 'Start Muster GmbH' })
  await page.goto('/#/startseite')
  const oben = page.getByRole('navigation', { name: 'Startseite' })
  await expect(oben.getByTestId('start-schritt')).toBeVisible()
  await expect(oben.getByRole('link', { name: /^Zu erledigen/ })).toBeVisible()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(/^Guten (Morgen|Tag|Abend), Erika$/)
  await expect(page.locator('#befehl')).toBeVisible()
  for (const n of ['Neue Rechnung', 'Beleg hochladen', 'Belege zuordnen']) await expect(page.getByRole('link', { name: n })).toBeVisible()
  const karten = page.getByTestId('karten-einrichtung').getByRole('link')
  await expect(karten).toHaveCount(3)
  await expect(karten.nth(0)).toContainText('Bank verbinden')
  await expect(karten.nth(2)).toContainText('Erste Rechnung schreiben')
  // no chat in the open edition
  await expect(page.getByText(/Chat/)).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  await bild(page, 'einrichtung')

  // keyboard: "+" opens with Enter, Escape closes it and the focus returns
  const plus = page.getByRole('button', { name: 'Weitere Tools' })
  await plus.focus()
  await page.keyboard.press('Enter')
  const menue = page.getByRole('menu', { name: 'Weitere Tools' })
  await expect(menue.getByRole('menuitem', { name: 'Zu erledigen' })).toBeFocused()
  await expect(menue.getByRole('menuitem', { name: 'Scannen' })).toBeVisible()
  await a11y(page)
  await page.keyboard.press('Escape')
  await expect(menue).toHaveCount(0)
  await expect(plus).toBeFocused()
})

test('Startseite im laufenden Betrieb: die Karten der wiederkehrenden Arbeit', async ({ page }) => {
  expect((await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' })).status).toBe(200) // synthetic seed password, leakguard: allow
  await page.goto('/#/startseite')
  const karten = page.getByTestId('karten-laufend').getByRole('link')
  await expect(karten).toHaveCount(3)
  await expect(karten.nth(1)).toContainText('Belege zuordnen')
  await expect(karten.nth(2)).toContainText('Umsätze abgleichen')
  await expect(page.getByTestId('start-frist')).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await bild(page, 'laufend')
})
