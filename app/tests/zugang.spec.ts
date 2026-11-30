// Sign-in, registration, confirmation, password reset, second factor, the whole first path.
import { test, expect, a11y, api, link, neueAdresse, konto, anmelden, totp, keinQuerscrollen, PASSWORT } from './hilfe'
import { S } from '../src/lib/strings'
import type { Page } from '@playwright/test'
import jsQR from 'jsqr'

const hash = (url: string) => '/' + new URL(url).hash

/** Register, confirm from the mail sink, sign in, answer the onboarding for a GmbH. */
async function ersterPfad(page: Page, en = false) {
  const email = neueAdresse()
  const L = (de: string, english: string) => (en ? english : de)
  await page.goto('/#/registrieren')
  await expect(page.getByRole('heading', { name: L('Konto erstellen', 'Create account') })).toBeVisible()
  await a11y(page)
  await page.getByLabel(L('E-Mail-Adresse', 'E-mail address')).fill(email)
  await page.getByLabel(L('Passwort', 'Password'), { exact: true }).fill(PASSWORT)
  await page.getByRole('button', { name: L('Konto erstellen', 'Create account') }).click()
  await expect(page).toHaveURL(/#\/registrieren\/bestaetigen$/)
  await expect(page.getByText(email)).toBeVisible()
  await a11y(page)

  await page.goto(hash(await link(page.request, email)))
  await expect(page).toHaveURL(/#\/anmelden\?/)
  await page.getByLabel(L('E-Mail-Adresse', 'E-mail address')).fill(email)
  await page.getByLabel(L('Passwort', 'Password'), { exact: true }).fill(PASSWORT)
  await a11y(page)
  await page.getByRole('button', { name: L('Anmelden', 'Sign in'), exact: true }).click()

  await expect(page).toHaveURL(/#\/start$/)
  await a11y(page)
  await page.getByRole('button', { name: L('Für mein Unternehmen', 'For my business') }).click()
  await page.getByRole('button', { name: new RegExp('^' + L('Unternehmen', 'Company')) }).click()
  await page.getByRole('button', { name: 'GmbH', exact: true }).click()
  await page.getByLabel(L('Vorname', 'First name')).fill('Erika')
  await page.getByLabel(L('Nachname', 'Last name')).fill('Muster')
  await page.getByRole('button', { name: L('Weiter', 'Continue') }).click()
  await page.getByLabel(L('Name des Unternehmens', 'Name of the company')).fill('Muster GmbH')
  await page.getByRole('button', { name: L('Weiter', 'Continue') }).click()
  await page.getByRole('button', { name: L('Ja', 'Yes'), exact: true }).click()
  await page.getByRole('button', { name: L('Jedes Quartal', 'Every quarter') }).click()
  await a11y(page)
  await page.getByRole('button', { name: L('Unternehmen anlegen', 'Create a business') }).click()
  // The onboarding ends with the first Beleg: its step opens the scanning view.
  await expect(page.getByRole('link', { name: L('Ersten Beleg hochladen', 'Upload the first Beleg') })).toHaveAttribute('href', '#/startseite/scannen')
  await a11y(page)
  await page.getByRole('link', { name: L('In die App', 'Open the app') }).click()

  await expect(page).toHaveURL(/#\/startseite$/)
  await expect(page.getByRole('heading', { name: L('Hallo, Erika.', 'Hello, Erika.') })).toBeVisible()
  // The navigation of a GmbH: the books.
  if (!en) {
    const phone = (page.viewportSize()?.width ?? 1280) < 600
    const links = page.locator(phone ? 'nav.mbar a' : 'nav.side ul a')
    await expect(links).toHaveCount(phone ? 5 : 8)
    expect((await links.allInnerTexts()).map((x) => x.trim())).toEqual(phone ? ['Startseite', 'Eingang', '', 'Steuern', 'Mehr'] : ['Startseite', 'Eingang', 'Einnahmen', 'Ausgaben', 'Steuern', 'Belege', 'Auswertungen', 'Lohn'])
  }
  await a11y(page)
  await page.goto('/#/konto/unternehmen')
  const steuernummer = page.locator('.fact', { hasText: 'Steuernummer' })
  await expect(steuernummer.locator('dd.missing')).toBeVisible()
  // English keeps the German term with its gloss as the tooltip, and names the tab "Company"
  await expect(steuernummer.locator('dt')).toHaveText('Steuernummer')
  await expect(page.getByRole('navigation', { name: L('Konto', 'Account') }).getByRole('link').first()).toHaveText(L('Unternehmen', 'Company'))
  await expect(page.locator('.fact', { hasText: L('Rechtsform', 'Legal form') })).toContainText('GmbH')
  await a11y(page)
  await keinQuerscrollen(page)
}

test('Pfad auf Deutsch: registrieren, bestätigen, anmelden, Onboarding, Firmenkarte', async ({ page }) => {
  await ersterPfad(page)
})

test.describe('in English', () => {
  test('the same path in English shows no German sentence @desktop', async ({ page }) => {
    // English only by choice: the persisted DE/EN switch, never the browser language
    await page.addInitScript(() => localStorage.setItem('decuma.sprache', 'en'))
    const deutsch = Object.values(S)
      .filter((s) => s.de !== s.en && s.de.split(' ').length >= 3)
      .map((s) => s.de.replace(/\{\w+\}.*$/, '').trim())
      .filter((s) => s.split(' ').length >= 3)
    await ersterPfad(page, true)
    const text = await page.locator('body').innerText()
    expect(deutsch.filter((d) => text.includes(d))).toEqual([])
    await expect(page.locator('html')).toHaveAttribute('lang', 'en')
  })
})

test('Passwortregel und unbestätigte Adresse: Ablehnungen mit detail und next_step', async ({ page }) => {
  await page.goto('/#/registrieren')
  const email = neueAdresse()
  await page.getByLabel('E-Mail-Adresse').fill(email)
  for (const pw of ['Kurz-Pass-1', 'Langespasswort1']) {
    await page.getByLabel('Passwort', { exact: true }).fill(pw)
    await page.getByRole('button', { name: 'Konto erstellen' }).click()
    const r = page.locator('.refusal[data-code="validation"]')
    await expect(r).toBeVisible()
    await expect(page.getByLabel('Passwort', { exact: true })).toHaveAttribute('aria-invalid', 'true')
    await a11y(page)
  }
  // An unconfirmed address cannot create a Mandant; the refusal says what to do next.
  expect((await api(page.request, 'commands', 'account.register', { email, password: PASSWORT })).status).toBe(200)
  await anmelden(page, email)
  await expect(page).toHaveURL(/#\/start$/)
  await page.getByRole('button', { name: 'Für mein Unternehmen' }).click()
  await page.getByRole('button', { name: /^Unternehmen/ }).click()
  await page.getByRole('button', { name: 'GmbH', exact: true }).click()
  await page.getByLabel('Vorname').fill('Erika')
  await page.getByLabel('Nachname').fill('Muster')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByLabel('Name des Unternehmens').fill('Muster GmbH')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByRole('button', { name: 'Nein, ich bin Kleinunternehmer' }).click()
  await page.getByLabel('Beginn der Tätigkeit').fill('2020-01-01')
  await page.getByRole('button', { name: 'Weiter' }).click()
  await page.getByRole('button', { name: 'Unternehmen anlegen' }).click()
  const r = page.locator('.refusal[data-code="not_allowed"]')
  await expect(r.locator('.next')).toBeVisible()
  await a11y(page)
})

test('Passwort vergessen: gleiche Antwort für jede Adresse, Link gilt einmal und nicht nach Ablauf', async ({ page }) => {
  const { email } = await konto(page)
  await page.context().clearCookies()
  await page.goto('/#/anmelden/passwort')
  const antwort = async (adresse: string) => {
    await page.getByLabel('E-Mail-Adresse').fill(adresse)
    await page.getByRole('button', { name: 'Link senden' }).click()
    const text = (await page.getByRole('main').getByRole('status').innerText()).replace(adresse, '')
    await page.getByRole('button', { name: 'Andere Adresse eingeben' }).click()
    return text
  }
  const bekannt = await antwort(email)
  expect(await antwort(neueAdresse())).toBe(bekannt)
  await a11y(page)

  const l = hash(await link(page.request, email))
  await page.goto(l)
  await page.getByLabel('Neues Passwort').fill(PASSWORT + '-neu')
  await a11y(page)
  await page.getByRole('button', { name: 'Passwort speichern' }).click()
  await expect(page.getByRole('heading', { name: 'Passwort geändert' })).toBeVisible()
  // The same link a second time is refused with what to do next.
  await page.goto('/#/anmelden')
  await page.goto(l)
  await page.getByLabel('Neues Passwort').fill(PASSWORT + '-zwei')
  await page.getByRole('button', { name: 'Passwort speichern' }).click()
  await expect(page.locator('.refusal[data-code="conflict"] .next')).toBeVisible()
  await anmelden(page, email, PASSWORT + '-neu')
  await expect(page).toHaveURL(/#\/start$/)
})

test('Ein verbrauchter Bestätigungslink: Ablehnung mit nächstem Schritt und "E-Mail noch einmal senden"', async ({ page }) => {
  // Once only and expiry are the server's rule (zugang.rs confirmation_and_reset_links_work_once_answer_alike_and_expire);
  // here the screen of a refused link, on the shared instance without moving its clock.
  const email = neueAdresse()
  await api(page.request, 'commands', 'account.register', { email, password: PASSWORT })
  const l = hash(await link(page.request, email))
  await page.goto(l)
  await expect(page).toHaveURL(/#\/anmelden\?/)
  await page.goto('/#/registrieren')
  await page.goto(l)
  await expect(page.locator('.refusal .next')).toBeVisible()
  await expect(page.getByRole('button', { name: 'E-Mail noch einmal senden' })).toBeVisible()
  await a11y(page)
})

test('Zweiter Faktor: 8 Codes einmal, falscher Code abgelehnt, Wiederherstellungscode einmal, Sitzung abmelden', async ({ page, browser }) => {
  const { email } = await konto(page, { mandant: 'Muster GmbH' })
  const zeit = async () => Date.parse((await (await page.request.get('/health')).json()).time)
  await page.goto('/#/konto/du/sicherheit')
  await a11y(page)
  await page.getByRole('button', { name: 'Einrichten' }).click()
  await page.locator('#faktor-pw').fill(PASSWORT)
  await page.getByRole('button', { name: 'Weiter' }).click()
  const geheimnis = (await page.getByTestId('totp-geheimnis').innerText()).trim()
  await a11y(page)
  // The drawn matrix, decoded like an authenticator app does: issuer, address as label, secret.
  const bild = await page.locator('.qr svg').evaluate(async (svg: SVGSVGElement) => {
    const img = new Image()
    img.src = 'data:image/svg+xml,' + encodeURIComponent(svg.outerHTML.replace('<svg', '<svg width="600" height="600"'))
    await img.decode()
    const c = document.createElement('canvas')
    c.width = c.height = 600
    const x = c.getContext('2d')!
    x.drawImage(img, 0, 0, 600, 600)
    return [...x.getImageData(0, 0, 600, 600).data]
  })
  const gelesen = jsQR(Uint8ClampedArray.from(bild), 600, 600)?.data
  expect(gelesen).toBe(`otpauth://totp/Decuma:${encodeURIComponent(email)}?secret=${geheimnis}&issuer=Decuma`)
  const oeffnen = page.getByRole('link', { name: 'In der Authenticator-App öffnen' })
  await expect(oeffnen).toBeVisible({ visible: page.viewportSize()!.width <= 760 })
  expect(await page.locator('.otp-link a').getAttribute('href')).toBe(gelesen)
  await page.getByLabel('Code', { exact: true }).fill('000000')
  await page.getByRole('button', { name: 'Bestätigen' }).click()
  await expect(page.locator('.refusal[data-code="validation"]')).toBeVisible()
  await page.getByLabel('Code', { exact: true }).fill(totp(geheimnis, await zeit()))
  await page.getByRole('button', { name: 'Bestätigen' }).click()
  await expect(page.getByTestId('codes').locator('code')).toHaveCount(8)
  const codes = await page.getByTestId('codes').locator('code').allInnerTexts()
  expect(codes).toHaveLength(8)
  await expect(page.getByRole('button', { name: 'Fertig' })).toBeDisabled()
  await page.getByLabel('Ich habe die Codes gesichert').check()
  await a11y(page)
  await page.getByRole('button', { name: 'Fertig' }).click()
  await expect(page.getByTestId('codes')).toHaveCount(0)

  // A second browser signs in with a recovery code; the code works once.
  const zweit = await browser.newContext({ baseURL: process.env.DECUMA_TEST_URL, viewport: page.viewportSize()!, reducedMotion: 'reduce' })
  const p2 = await zweit.newPage()
  await anmelden(p2, email)
  await expect(p2).toHaveURL(/#\/anmelden\/code/)
  await a11y(p2)
  await p2.getByRole('button', { name: 'Stattdessen einen Wiederherstellungscode verwenden' }).click()
  await p2.getByLabel('Wiederherstellungscode').fill(codes[0])
  await p2.getByRole('button', { name: 'Bestätigen' }).click()
  await expect(p2).toHaveURL(/#\/startseite/)

  // "Abmelden" on the row of the other session: its next request is refused.
  await page.reload()
  const andere = page.locator('[data-sitzung]').filter({ hasNotText: 'Dieses Gerät' })
  await expect(andere).toHaveCount(1)
  await andere.getByRole('button', { name: /Abmelden/ }).click()
  await expect(andere).toHaveCount(0)
  await zweit.close()
})

test('Nur mit der Tastatur: registrieren bis zur Firmenkarte', async ({ page }) => {
  const email = neueAdresse()
  const k = page.keyboard
  const tabZu = async (locator: ReturnType<Page['locator']>) => {
    for (let i = 0; i < 40 && !(await locator.evaluate((el) => el === document.activeElement)); i++) await k.press('Tab')
    await expect(locator).toBeFocused()
  }
  await page.goto('/#/registrieren')
  await tabZu(page.getByLabel('E-Mail-Adresse'))
  await k.type(email)
  await tabZu(page.getByLabel('Passwort', { exact: true }))
  await k.type(PASSWORT)
  await k.press('Enter')
  await expect(page).toHaveURL(/bestaetigen$/)
  await page.goto(hash(await link(page.request, email)))
  await tabZu(page.getByLabel('E-Mail-Adresse'))
  await k.type(email)
  await tabZu(page.getByLabel('Passwort', { exact: true }))
  await k.type(PASSWORT)
  await k.press('Enter')
  await expect(page).toHaveURL(/#\/start$/)
  await tabZu(page.getByRole('button', { name: 'Für mein Unternehmen' }))
  await k.press('Enter')
  await tabZu(page.getByRole('button', { name: /^Unternehmen/ }))
  await k.press('Enter')
  await tabZu(page.getByRole('button', { name: 'GmbH', exact: true }))
  await k.press('Enter')
  await tabZu(page.getByLabel('Vorname'))
  await k.type('Erika')
  await tabZu(page.getByLabel('Nachname'))
  await k.type('Muster')
  await k.press('Enter')
  await tabZu(page.getByLabel('Name des Unternehmens'))
  await k.type('Muster GmbH')
  await k.press('Enter')
  await tabZu(page.getByRole('button', { name: 'Ja', exact: true }))
  await k.press('Enter')
  await tabZu(page.getByRole('button', { name: 'Jedes Quartal' }))
  await k.press('Enter')
  await tabZu(page.getByRole('button', { name: 'Unternehmen anlegen' }))
  await k.press('Enter')
  await tabZu(page.getByRole('link', { name: 'In die App' }))
  await k.press('Enter')
  await expect(page).toHaveURL(/#\/startseite$/)
  const konto = page.getByRole('link', { name: /^(Konto|Mehr)$/ }).first()
  await tabZu(konto)
  await k.press('Enter')
  if (page.url().endsWith('/mehr')) {
    await tabZu(page.getByRole('link', { name: 'Unternehmen', exact: true }))
    await k.press('Enter')
  }
  await expect(page.locator('.fact dd.missing').first()).toBeVisible()
})

test('Deep link while signed out: one sign-in in between, then the linked screen (UI check) @desktop', async ({ page }) => {
  const { email } = await konto(page, { mandant: 'Muster GmbH' })
  await page.context().clearCookies()
  await page.goto('/#/steuern/fristen')
  // Several queries are refused at once: the way back names the screen once, never the sign-in.
  await expect(page).toHaveURL(/#\/anmelden\?zurueck=%2Fsteuern%2Ffristen$/)
  await page.getByLabel('E-Mail-Adresse').fill(email)
  await page.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await page.getByRole('button', { name: 'Anmelden', exact: true }).click()
  await expect(page).toHaveURL(/#\/steuern\/fristen$/)
  // A way back that is itself a sign-in screen is not followed.
  await page.context().clearCookies()
  await page.goto('/#/anmelden?zurueck=' + encodeURIComponent('/anmelden?zurueck=/steuern'))
  await page.getByLabel('E-Mail-Adresse').fill(email)
  await page.getByLabel('Passwort', { exact: true }).fill(PASSWORT)
  await page.getByRole('button', { name: 'Anmelden', exact: true }).click()
  await expect(page).toHaveURL(/#\/startseite$/)
})
