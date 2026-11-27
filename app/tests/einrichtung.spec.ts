// Self-hosted first access (ADR 0036): the Einrichtungslink creates the first Account without a
// confirmation mail, offers the second factor and leads into the onboarding; a used link says so;
// closed registration shows no "Registrieren". Its own instance with registration closed.
import { test as basis, expect, a11y, neueAdresse, totp, keinQuerscrollen, PASSWORT } from './hilfe'
import { starte } from './instanz'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte([], { DECUMA_REGISTRATION: 'geschlossen' })
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

test('Einrichtungslink: Account ohne Bestätigungsmail, zweiter Faktor, Onboarding; der Link gilt einmal', async ({ page }) => {
  const { link } = await (await page.request.post('/dev/einrichtungslink')).json()
  const ziel = link.slice(link.indexOf('/#/'))
  await page.goto(ziel)
  await expect(page.getByRole('heading', { name: 'Decuma einrichten' })).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  await page.getByLabel('E-Mail-Adresse').fill(neueAdresse())
  await page.getByLabel(/^Passwort$/).fill(PASSWORT)
  await page.getByRole('button', { name: 'Account anlegen' }).click()
  await expect(page).toHaveURL(/#\/einrichtung\/zweiter-faktor$/)
  await expect(page.getByRole('heading', { name: 'Zweiten Faktor einrichten' })).toBeVisible()
  const geheimnis = (await page.getByTestId('totp-geheimnis').innerText()).trim()
  const zeit = Date.parse((await (await page.request.get('/health')).json()).time)
  await page.getByLabel('Code', { exact: true }).fill(totp(geheimnis, zeit))
  await page.getByRole('button', { name: 'Bestätigen' }).click()
  await page.getByLabel('Ich habe die Codes gesichert').check()
  await a11y(page)
  await page.getByRole('button', { name: 'Weiter' }).click()
  await expect(page).toHaveURL(/#\/start$/)

  // The same link again, in a fresh browser: used.
  await page.context().clearCookies()
  await page.goto('about:blank')
  await page.goto(ziel)
  await expect(page.getByRole('heading', { name: 'Dieser Einrichtungslink wurde schon verwendet' })).toBeVisible()
  await expect(page.getByText('docker compose exec decuma decuma setup-link')).toBeVisible()
  await a11y(page)
})

// Copy only: the screens at 390 px are walked by zugang.spec and gehostet.spec.
test('Registrierung geschlossen: die Anmeldung nennt die Einladung, #/registrieren sagt, was los ist; ohne Account zeigt die Anmeldung den Einrichtungsbefehl @desktop', async ({ page }) => {
  await page.goto('/#/anmelden')
  await expect(page.getByText('Neue Personen kommen über eine Einladung des Inhabers dazu.', { exact: false })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Registrieren' })).toHaveCount(0)
  await expect(page.getByText('Melde dich mit deiner E-Mail-Adresse und deinem Passwort an.')).toBeVisible()
  await expect(page.getByRole('link', { name: 'Passwort vergessen?' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Passwort anzeigen' })).toBeVisible()
  // The website link is the hosted edition's only.
  await expect(page.getByRole('link', { name: 'Zur Website' })).toHaveCount(0)
  await page.goto('/#/registrieren')
  await expect(page.getByRole('heading', { name: 'Registrierung ist geschlossen' })).toBeVisible()
  await expect(page.getByText('Bitte den Inhaber um eine Einladung', { exact: false })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Zurück zur Anmeldung' })).toBeVisible()
  await a11y(page)

  // self-hosted without an Account: the sign-in shows the set-up command for the server
  await page.route('**/v1/queries/installation.links', async (route) => {
    const res = await route.fetch()
    await route.fulfill({ response: res, json: { ...(await res.json()), eingerichtet: false } })
  })
  await page.goto('/#/anmelden')
  await page.reload()
  await expect(page.getByRole('heading', { name: 'Diese Installation hat noch keinen Account' })).toBeVisible()
  await expect(page.getByText('docker compose exec decuma decuma setup-link')).toBeVisible()
})
