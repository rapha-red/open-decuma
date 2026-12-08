// Berater in the browser (#17 #31 #38 #62): the Inhaber grants a Berater Zugriff (Beruf, no
// Freigabe switch, the line on the Berater's responsibility); the Berater registers, lands on Alle
// Mandanten, opens the Mandant, records a Prüfvermerk on a Meldung, has Konto without Team and
// gives the Zugriff up; the Inhaber sees the Prüfvermerk at the Freigabe. Runs at 390 px and at 1280 px. With SHOTS=<dir>
// it saves a screenshot of each screen there.
import type { Browser, Page } from '@playwright/test'
import { test as basis, expect, a11y, api, konto, link, neueAdresse, keinQuerscrollen, faktorAn, PASSWORT } from './hilfe'
import { starte } from './instanz'

const UHR = '2026-04-02T09:00:00Z'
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
test.beforeEach(async ({ page }) => page.clock.setFixedTime(new Date(UHR)))

async function zweite(browser: Browser, baseURL: string, width: number) {
  const ctx = await browser.newContext({ baseURL, locale: 'de-DE', reducedMotion: 'reduce', viewport: { width, height: 844 } })
  const p = await ctx.newPage()
  await p.clock.setFixedTime(new Date(UHR))
  return { p, close: () => ctx.close() }
}
const foto = async (p: Page, name: string, projekt: string) => {
  if (process.env.SHOTS) await p.screenshot({ path: `${process.env.SHOTS}/${projekt}-${name}.png`, fullPage: true })
}

test('Berater: Zugriff erteilen, Kanzlei, Prüfvermerk festhalten, Konto ohne Team; der Inhaber sieht ihn an der Freigabe', async ({ page, browser, baseURL }, info) => {
  const projekt = info.project.name
  const { mandant } = await konto(page, { mandant: 'Kanzlei Muster GmbH' })
  // Granting Zugriff needs the second factor (step-up, ADR 0036).
  await faktorAn(page.request)
  const h = { 'Decuma-Mandant': mandant! }
  expect((await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h)).status).toBe(200)
  const email = neueAdresse()

  await page.goto('/#/konto/team/neu')
  const sheet = page.getByRole('dialog', { name: 'Zugriff erteilen' })
  await sheet.getByLabel('E-Mail-Adresse').fill(email)
  await sheet.getByRole('radio', { name: 'Berater' }).check()
  // No profession is preselected: the person states it.
  await expect(sheet.getByLabel(/^Beruf/)).toHaveValue('')
  await sheet.getByLabel(/^Beruf/).selectOption('steuerberater')
  await expect(sheet.getByRole('switch', { name: 'Darf Meldungen freigeben' })).toHaveCount(0)
  await expect(sheet).toContainText('verantwortet er selbst')
  await a11y(page)
  await foto(page, 'team-neu-berater', projekt)
  await sheet.getByRole('button', { name: 'Einladen' }).click()
  await expect(page.getByRole('row', { name: new RegExp(email) })).toContainText('Berater, Steuerberater:in')

  // The Berater registers through the link.
  const b = await zweite(browser, baseURL!, page.viewportSize()!.width)
  await b.p.goto('/' + new URL(await link(page.request, email)).hash)
  await b.p.getByRole('button', { name: 'Annehmen' }).click()
  await b.p.getByRole('link', { name: 'Registrieren' }).click()
  await b.p.getByLabel('Dein Name').fill('Petra Muster')
  // The Inhaber's Beruf is a prefill; the Berater confirms or changes it.
  await expect(b.p.getByLabel(/^Beruf/)).toHaveValue('steuerberater')
  await b.p.getByLabel(/^Beruf/).selectOption('wirtschaftspruefer')
  await b.p.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await b.p.getByRole('button', { name: 'Konto erstellen und annehmen' }).click()
  // The Zugriff comes with the confirmed address (the link of the newest mail to it).
  await expect(b.p).toHaveURL(/#\/registrieren\/bestaetigen$/)
  await b.p.goto('/' + new URL(await link(page.request, email)).hash)
  await expect(b.p).toHaveURL(/#\/anmelden\?/)
  await b.p.getByLabel('E-Mail-Adresse').fill(email)
  await b.p.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await b.p.getByRole('button', { name: 'Anmelden', exact: true }).click()

  // A Berater lands on Alle Mandanten (#62): one row with what waits and the Account the Mandant
  // belongs to as its Kunde; "Öffnen" leads into the Mandant.
  await expect(b.p).toHaveURL(/#\/kanzlei$/)
  const zeile = b.p.getByRole('row', { name: /Kanzlei Muster GmbH/ })
  await expect(zeile).toContainText('Meldungen ohne Prüfvermerk')
  await expect(zeile).toContainText('Erika Muster')
  await a11y(b.p)
  await keinQuerscrollen(b.p)
  await foto(b.p, 'kanzlei', projekt)
  await zeile.getByRole('button', { name: /^Öffnen/ }).click()
  await expect(b.p.locator('.als-team')).toContainText('Du arbeitest als Berater in Kanzlei Muster GmbH')
  await b.p.goto('/#/steuern/ustva-2026-03')

  // The Prüfvermerk: no Freigabe, one action.
  await expect(b.p.getByText('Die Freigabe gibt nur der Mandant.').first()).toBeVisible()
  await b.p.getByRole('link', { name: 'Prüfvermerk festhalten' }).click()
  const pv = b.p.getByRole('dialog', { name: 'Prüfvermerk festhalten' })
  await pv.getByLabel('Umfang').selectOption('vorsteuer')
  await pv.getByLabel('Kommentar').fill('Vorsteuer abgestimmt')
  await a11y(b.p)
  await foto(b.p, 'pruefvermerk', projekt)
  await pv.getByRole('button', { name: 'Festhalten' }).click()
  await expect(b.p.locator('.toast')).toContainText('Prüfvermerk festgehalten.')
  await expect(b.p.getByTestId('pruefvermerk')).toContainText('gilt für diese Werte')
  await keinQuerscrollen(b.p)

  // Konto with Verwalten: Unternehmen and Automatisierung, no Team section.
  await b.p.goto('/#/konto/unternehmen')
  await expect(b.p.getByRole('navigation', { name: 'Konto' }).getByRole('link')).toHaveText(['Unternehmen', 'Automatisierung', 'Du'])
  await expect(b.p.getByRole('heading', { name: 'Team und Zugriffe' })).toHaveCount(0)
  await foto(b.p, 'konto', projekt)

  // Zugriff abgeben (#62): only after typing the Mandant's name; then it leaves the list.
  await b.p.goto('/#/kanzlei')
  await b.p.getByRole('button', { name: 'Weitere Aktionen für Kanzlei Muster GmbH' }).click()
  await b.p.getByRole('menuitem', { name: 'Zugriff abgeben' }).click()
  const abgeben = b.p.getByRole('dialog', { name: 'Zugriff auf Kanzlei Muster GmbH abgeben?' })
  await expect(abgeben.getByRole('button', { name: 'Zugriff abgeben' })).toBeDisabled()
  await abgeben.getByLabel('Gib zur Bestätigung den Namen des Mandanten ein').fill('Kanzlei Muster GmbH')
  await a11y(b.p)
  await foto(b.p, 'abgeben', projekt)
  await abgeben.getByRole('button', { name: 'Zugriff abgeben' }).click()
  await expect(b.p.locator('.toast')).toContainText('Zugriff auf Kanzlei Muster GmbH abgegeben.')
  await expect(b.p.getByRole('row', { name: /Kanzlei Muster GmbH/ })).toHaveCount(0)
  await b.close()

  // The Inhaber sees it at the Freigabe, with the Beruf as self-declared.
  await page.goto('/#/steuern/ustva-2026-03/freigabe')
  const line = page.getByTestId('pruefvermerk')
  await expect(line).toContainText('Prüfvermerk von Petra Muster')
  await expect(line).toContainText('Wirtschaftsprüfer:in · Beruf selbst angegeben · nur Vorsteuer')
  await a11y(page)
  await keinQuerscrollen(page)
  await foto(page, 'freigabe-pruefvermerk', projekt)
})
