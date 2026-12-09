// The shell and the Startseite against the prototype (package A): the one field, the count of
// "Zu erledigen" equal to its rows, breadcrumbs below the first level, the notification centre.
// Each runs at 390 px and at 1280 px.
import type { Page } from '@playwright/test'
import { test, expect, a11y, api, konto, keinQuerscrollen } from './hilfe'

async function muster(page: Page) {
  const r = await api(page.request, 'commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
}

test('Startseite: das eine Feld sucht wie die Suche der Shell und öffnet Seiten; „Beleg hochladen“ führt zum Scannen @smoke', async ({ page }) => {
  await muster(page)
  await page.goto('/#/startseite')
  const feld = page.locator('#befehl')
  await expect(feld).toBeVisible()
  await expect(page.getByText(/gehosteten Tarifen/)).toHaveCount(0) // no AI promise in the open edition (ADR 0049)
  await a11y(page)
  await keinQuerscrollen(page)
  // a page of the register
  await feld.fill('Fristen')
  await expect(page.getByTestId('befehl-treffer').getByRole('link', { name: /^Fristen/ }).first()).toBeVisible()
  await feld.press('Enter')
  await expect(page).toHaveURL(/#\/steuern\/fristen$/)
  // a search hit from the data of the Mandant, opened with Enter or the link
  await page.goto('/#/startseite')
  await page.locator('#befehl').fill('Versicherung Muster')
  await expect(page.getByTestId('befehl-treffer').getByRole('link').first()).toBeVisible()
  await page.locator('#befehl').press('Enter')
  await expect(page).toHaveURL(/#\/(eingang|belege\/alle|auswertungen\/journal)\//)
  // the quick action leads to the scanning view
  await page.goto('/#/startseite')
  await page.getByRole('link', { name: 'Beleg hochladen' }).click()
  await expect(page).toHaveURL(/#\/startseite\/scannen$/)
})

test('Startseite: bis die Daten da sind, steht dort „Wird geladen“, kein Nächster Schritt und keine Entwarnung @desktop', async ({ page }) => {
  await muster(page)
  await page.route('**/v1/queries/mandant.readiness', async (r) => {
    await new Promise((ok) => setTimeout(ok, 1500))
    await r.continue()
  })
  // The Startseite waits for these three queries: the test waits on their responses.
  const daten = ['mandant.get', 'mandant.readiness', 'attention.list'].map((q) => page.waitForResponse((r) => r.url().endsWith(`/v1/queries/${q}`)))
  await page.goto('/#/startseite')
  await expect(page.getByTestId('start-laedt')).toBeVisible()
  await expect(page.getByTestId('start-schritt')).toHaveCount(0)
  await Promise.all(daten)
  await expect(page.getByTestId('start-laedt')).toHaveCount(0)
  await expect(page.getByTestId('start-schritt')).toHaveCount(1)
})

test('Zu erledigen: die Zahl in der Kopfzeile der Startseite ist die Zahl der Zeilen; gleiche Regel-Fragen sind eine Zeile mit Anzahl; Rückfragen stehen zuerst', async ({ page }) => {
  await muster(page)
  // Right after the instance starts the outbox may still be delivering the seed's events, and the
  // asks of the Regel appear one by one: poll until the count of open asks stays the same.
  const h = { 'Decuma-Mandant': (await api(page.request, 'queries', 'mandant.list')).body.rows[0].mandant_id }
  const offen = async () => (await api(page.request, 'queries', 'confirmation.list', { filter: { state: ['offen'] }, per_page: 100 }, h)).body?.rows?.length ?? -1
  let vorher = -1
  await expect.poll(async () => { const n = await offen(); const stabil = n >= 26 && n === vorher; vorher = n; return stabil }, { timeout: 50_000, intervals: [500] }).toBe(true)
  await page.goto('/#/startseite/erledigen')
  const zeilen = page.locator('.queue > li')
  await expect(zeilen.first()).toBeVisible()
  const n = await zeilen.count()
  await page.goto('/#/startseite')
  const link = page.getByRole('navigation', { name: 'Startseite' }).getByRole('link', { name: /^Zu erledigen/ })
  await expect(link.locator('.count')).toHaveText(String(n))
  await link.click()
  // the seed holds 26 identical asks of one Regel (one per Buchung): one row, with its count
  const regel = page.getByTestId('bestaetigung')
  await expect(regel).toHaveCount(1)
  await expect(regel).toContainText('26 Mal')
  await expect(regel.getByRole('button', { name: 'Alle 26 ablehnen' })).toBeVisible()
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
    const w = await page.locator('.top .bell svg').evaluate((e) => e.getBoundingClientRect().width)
    expect(w).toBeGreaterThanOrEqual(18)
  }
  await zeile.getByRole('button', { name: /Öffnen/ }).click()
  // The newest notification of the seed: a Beleg or, since the seed transmits the year, a Meldung.
  await expect(page).toHaveURL(/#\/(eingang|steuern)\//)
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

test('Seitenleiste eingeklappt (bis 1100 px und per Knopf): jeder Link zeigt sein Symbol, kein Text (#47) @desktop', async ({ page }) => {
  await muster(page)
  const nur_symbole = async () => {
    const links = page.locator('nav.side a:not(.wordmark)')
    expect(await links.count()).toBeGreaterThan(3)
    for (const a of await links.all()) expect((await a.locator('svg').first().boundingBox())?.width ?? 0).toBeGreaterThan(0)
    await expect(page.locator('nav.side .lbl:visible')).toHaveCount(0)
  }
  await page.setViewportSize({ width: 1000, height: 800 })
  await page.goto('/#/startseite')
  await expect(page.getByRole('button', { name: 'Seitenleiste aufklappen' })).toBeVisible()
  await nur_symbole()
  await page.setViewportSize({ width: 1280, height: 860 })
  await page.getByRole('button', { name: 'Seitenleiste einklappen' }).click()
  await nur_symbole()
})

test('Hinweise: zwei Hinweise mit derselben Referenz stehen beide in der Liste, nicht „Wird geladen“ (#48) @desktop', async ({ page }) => {
  await muster(page)
  const n = (text: string) => ({ kind: 'notice', text, reference: 'verprobung-2026', source: 'Jahresabschluss 2026', amount: '1.00', href: '#/steuern/jahresabschluss/2026/vorbereiten', overdue: false, next_command: 'closing.workbook', needs_person: false })
  await page.route('**/v1/queries/attention.list', async (route) => {
    const res = await route.fetch()
    await route.fulfill({ response: res, json: { items: [n('Umsatzsteuer 19 %: Differenz 1,00 Euro.'), n('Umsatzsteuer 7 %: Differenz 1,00 Euro.')] } })
  })
  await page.goto('/#/steuern/hinweise')
  await expect(page.getByTestId('hinweise').locator('li')).toHaveCount(2)
  await expect(page.getByText('Wird geladen')).toHaveCount(0)
})

test('Ein Toast aus einem Sheet steht über dem Sheet und ist lesbar, das Sheet bleibt offen (#45)', async ({ page }) => {
  await konto(page, { mandant: 'Toast Muster GmbH' })
  await page.goto('/#/konto/automatisierung/freigaberichtlinie')
  const sheet = page.getByRole('dialog', { name: 'Freigaberichtlinie' })
  await sheet.getByLabel('Buchung, Regel', { exact: true }).selectOption('darf_allein')
  const toast = page.locator('.toast')
  await expect(toast).toHaveText('Gespeichert.')
  await expect(sheet).toBeVisible()
  // Nothing covers it (the modal sits in the top layer): the element at its centre is the toast.
  const oben = await toast.evaluate((el) => {
    const r = el.getBoundingClientRect()
    return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
  })
  expect(oben).toBe(true)
})
