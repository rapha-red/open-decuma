// The shell and the Startseite against the prototype (package A): the one field, the count of
// "Zu erledigen" equal to its rows, breadcrumbs below the first level, the notification centre.
// Each runs at 390 px and at 1280 px.
import type { Page } from '@playwright/test'
import { test, expect, a11y, api, keinQuerscrollen } from './hilfe'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
}

test('Startseite: das eine Feld sucht Vorgänge und öffnet Seiten per Befehl; Büroklammer und Kamera führen zum Scannen', async ({ page }) => {
  await muster(page)
  await page.goto('/#/startseite')
  const feld = page.locator('#befehl')
  await expect(feld).toBeVisible()
  // The test instance reads Belege (DECUMA_LESUNG=fake): no line about the hosted plans.
  await expect(page.getByTestId('cmd-quiet')).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
  // a command
  await feld.fill('Fristen')
  await expect(page.getByTestId('befehl-treffer').getByRole('link', { name: /Fristen ansehen/ })).toBeVisible()
  await feld.press('Enter')
  await expect(page).toHaveURL(/#\/steuern\/fristen$/)
  // a search hit from the data of the Mandant, opened with Enter or the link
  await page.goto('/#/startseite')
  await page.locator('#befehl').fill('Versicherung Muster')
  await expect(page.getByTestId('befehl-treffer').getByRole('link').first()).toBeVisible()
  await page.locator('#befehl').press('Enter')
  await expect(page).toHaveURL(/#\/(eingang|belege\/alle|auswertungen\/journal)\//)
  // the camera leads to the scanning view
  await page.goto('/#/startseite')
  await page.getByRole('link', { name: 'Belege scannen' }).first().click()
  await expect(page).toHaveURL(/#\/startseite\/scannen$/)
})

test('Startseite selbst gehostet ohne Leseport: die Zeile sagt, dass Fragen und das Lesen von Belegen in den gehosteten Tarifen kommen', async ({ page }) => {
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), lesung: false } })
  })
  await muster(page)
  await page.goto('/#/startseite')
  await expect(page.getByTestId('cmd-quiet')).toHaveText('Fragen und das automatische Lesen von Belegen gibt es in den gehosteten Tarifen.')
})

test('Startseite: bis die Daten da sind, steht dort „Wird geladen“, kein Nächster Schritt und keine Entwarnung', async ({ page }) => {
  await muster(page)
  await page.route('**/v1/queries/mandant.bereitschaft', async (r) => {
    await new Promise((ok) => setTimeout(ok, 1500))
    await r.continue()
  })
  await page.goto('/#/startseite')
  await expect(page.getByTestId('start-laedt')).toBeVisible()
  await expect(page.locator('.naechster')).toHaveCount(0)
  await expect(page.getByTestId('start-laedt')).toHaveCount(0)
  await expect(page.locator('.naechster')).toHaveCount(1)
})

test('Zu erledigen: die Zahl am Tab ist die Zahl der Zeilen; gleiche Regel-Fragen sind eine Zeile mit Anzahl; Rückfragen stehen zuerst', async ({ page }) => {
  await muster(page)
  await page.goto('/#/startseite/erledigen')
  const zeilen = page.locator('.queue > li')
  await expect(zeilen.first()).toBeVisible()
  const tab = page.getByRole('navigation', { name: 'Startseite' }).getByRole('link', { name: /^Zu erledigen/ })
  await expect(tab.locator('.count')).toHaveText(String(await zeilen.count()))
  // the seed holds sixteen identical asks of one Regel (one per Buchung): one row, with its count
  const regel = page.getByTestId('bestaetigung')
  await expect(regel).toHaveCount(1)
  await expect(regel).toContainText('16 Mal')
  await expect(regel.getByRole('button', { name: 'Alle 16 ablehnen' })).toBeVisible()
  // Rückfragen first
  await expect(zeilen.first().locator('.status')).toContainText('Rückfrage')
  await a11y(page)
  await keinQuerscrollen(page)
})

test('Brotkrumen unterhalb der ersten Ebene: Benachrichtigungen, Verlauf, Suche führen zurück zur Startseite', async ({ page, isMobile }) => {
  await muster(page)
  for (const [pfad, name] of [['/#/benachrichtigungen', 'Benachrichtigungen'], ['/#/verlauf', 'Verlauf'], ['/#/suche/Versicherung', 'Suche']]) {
    await page.goto(pfad)
    const krumen = page.getByRole('navigation', { name: 'Brotkrumen' })
    await expect(krumen).toBeVisible()
    if (!isMobile) await expect(krumen.getByRole('listitem').last()).toHaveText(name)
    await keinQuerscrollen(page)
    await krumen.getByRole('link', { name: /Startseite/ }).first().click()
    await expect(page).toHaveURL(/#\/startseite$/)
  }
})

test('Benachrichtigungen: jede Zeile hat „Öffnen“, das zum Ziel führt; die Glocke bleibt ein Symbol', async ({ page, isMobile }) => {
  await muster(page)
  await page.goto('/#/benachrichtigungen')
  const zeile = page.getByTestId('benachrichtigung').first()
  await expect(zeile.getByRole('button', { name: /Öffnen/ })).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  if (!isMobile) {
    const w = await page.locator('.side .bell svg').evaluate((e) => e.getBoundingClientRect().width)
    expect(w).toBeGreaterThanOrEqual(18)
  }
  await zeile.getByRole('button', { name: /Öffnen/ }).click()
  await expect(page).toHaveURL(/#\/eingang\//)
})

test('Mehr (Telefon): Mandant-Auswahl, Bücher, Auf einen Blick, Konto; Eingang steht nur in der Leiste unten', async ({ page, isMobile }) => {
  test.skip(!isMobile, 'the phone list')
  await muster(page)
  await page.goto('/#/mehr')
  await expect(page.getByLabel('Unternehmen')).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Auf einen Blick' })).toBeVisible()
  for (const n of ['Zu erledigen', 'Benachrichtigungen', 'Verlauf']) await expect(page.locator('.mehr-liste').getByRole('link', { name: new RegExp(n) })).toBeVisible()
  await expect(page.locator('.mehr-liste').getByRole('link', { name: 'Eingang' })).toHaveCount(0)
  await a11y(page)
  await keinQuerscrollen(page)
})

test.describe('in English', () => {
  test('Abschnitte heißen Home, Inbox, Income, Expenses, Reports; Benachrichtigungen kommen auf Englisch', async ({ page, isMobile }) => {
    await page.addInitScript(() => localStorage.setItem('decuma.sprache', 'en'))
    await muster(page)
    await page.goto('/#/benachrichtigungen')
    await expect(page.getByTestId('benachrichtigung').filter({ hasText: 'is ready for the Freigabe' }).first()).toBeVisible()
    await expect(page.getByText('ist bereit zur Freigabe')).toHaveCount(0)
    if (!isMobile) for (const n of ['Income', 'Expenses', 'Reports']) await expect(page.locator('nav.side').getByRole('link', { name: n })).toBeVisible()
    // the bottom bar (phone) and the side navigation speak English too
    for (const n of ['Home', 'Inbox']) await expect(page.locator(isMobile ? 'nav.mbar' : 'nav.side').getByRole('link', { name: new RegExp(`\\b${n}\\b`) })).toBeVisible()
    await a11y(page)
  })
})
