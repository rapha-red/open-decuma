// The generic hook for a build with more crates (`installation.links.erweiterung`): the app loads
// the ES module it names, shows its Konto tab to the Inhaber and its public page without sign-in.
// The open build has no extension; here a stand-in module is routed in.
import { test, expect, a11y, api, konto } from './hilfe'
import type { Page } from '@playwright/test'

const MODUL = `export default {
  seiten: [
    { pfad: 'konto/beispiel', ort: 'konto', titel: { de: 'Beispiel', en: 'Example' }, visible: (k) => k.angemeldet },
    { pfad: 'oeffentlich', ort: 'oeffentlich', titel: { de: 'Öffentlich', en: 'Public' } },
    // shown only to whom its query answers (no installation knows this one)
    { pfad: 'konto/versteckt', ort: 'konto', titel: { de: 'Versteckt', en: 'Hidden' }, visible: (k) => k.angemeldet && k.call('queries', 'example.unknown', {}).then(() => true) },
  ],
  zeigen(el, k) { el.innerHTML = '<h2>Seite ' + k.pfad + ' ' + k.lang + ' ' + (k.angemeldet ? 'mit' : 'ohne') + ' Sitzung</h2>' },
}`

async function mitErweiterung(page: Page) {
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: MODUL }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), erweiterung: '/test-erweiterung.js' } })
  })
}

test('Erweiterung: Konto-Tab für den Inhaber, öffentliche Seite ohne Sitzung, Sichtbarkeit je Seite', async ({ page }) => {
  await mitErweiterung(page)
  await page.goto('/#/oeffentlich')
  await expect(page.getByRole('heading', { name: 'Seite /oeffentlich de ohne Sitzung' })).toBeVisible()
  await page.goto('/#/anmelden')
  await expect(page.getByRole('link', { name: 'Öffentlich' })).toBeVisible()
  // signed in without a Mandant: a public page is not led to the onboarding
  await konto(page)
  await page.goto('/#/startseite')
  await page.reload()
  await expect(page).toHaveURL(/#\/start$/)
  await page.goto('/#/oeffentlich')
  await expect(page.getByRole('heading', { name: /^Seite \/oeffentlich/ })).toBeVisible()
  await expect(page).toHaveURL(/#\/oeffentlich$/)
  await konto(page, { mandant: 'Erweiterung GmbH' })
  await page.goto('/#/konto/beispiel')
  await expect(page.getByRole('navigation', { name: 'Konto' }).getByRole('link', { name: 'Beispiel' })).toBeVisible()
  // `visible` per page: Beispiel needs the session, a rejected check hides Versteckt
  await expect(page.getByRole('navigation', { name: 'Konto' }).getByRole('link', { name: 'Versteckt' })).toHaveCount(0)
  await expect(page.getByRole('heading', { name: 'Seite /konto/beispiel de mit Sitzung' })).toBeVisible()
  // five groups (a hosted build's Tarif is such a fifth tab) fit a phone: no tab is cut at the edge
  const breite = page.viewportSize()!.width
  for (const a of await page.getByRole('navigation', { name: 'Konto' }).getByRole('link').all()) {
    const b = (await a.boundingBox())!
    expect(b.x + b.width, await a.innerText()).toBeLessThanOrEqual(breite)
  }
  await a11y(page)
})

test('ohne Erweiterung gibt es die Seiten nicht', async ({ page }) => {
  await page.goto('/#/oeffentlich')
  await expect(page).toHaveURL(/#\/anmelden/)
})

test('gehostet: die Zeile unter dem Feld der Startseite kommt aus der Erweiterung, nie „in den gehosteten Tarifen“', async ({ page }) => {
  const modul = `export default { seiten: [], zeigen() {}, einschub(el, k) { if (k.ort === 'startseite.befehlsfeld') el.innerHTML = '<p data-testid="start-tarif">Zeile der Erweiterung.</p>' } }`
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: modul }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), gehostet: true, erweiterung: '/test-erweiterung.js' } })
  })
  await konto(page, { mandant: 'Gehostet Muster GmbH' })
  await page.goto('/#/startseite')
  await expect(page.getByTestId('start-tarif')).toHaveText('Zeile der Erweiterung.')
})

test('Erweiterung auf der Startseite und in der Navigation: eigener Composer, eigene Routen, Eintrag mit Zähler', async ({ page }) => {
  const modul = `export default {
    seiten: [
      { pfad: 'startseite/x', ort: 'startseite', titel: { de: 'Feld', en: 'Field' } },
      { pfad: 'beispiele', ort: 'navigation', titel: { de: 'Beispiele', en: 'Examples' }, icon: 'M4 4h16v16H4z', zaehler: () => 3 },
    ],
    zeigen(el, k) { el.innerHTML = '<p data-testid="ext">' + k.pfad + '</p>' },
  }`
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: modul }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), erweiterung: '/test-erweiterung.js' } })
  })
  await konto(page, { mandant: 'Feld Muster GmbH' })
  await page.goto('/#/startseite')
  // the composer slot: the extension stands in place of the app's composer; top line, greeting and cards stay
  await expect(page.getByTestId('start-slot').getByTestId('ext')).toHaveText('/startseite')
  await expect(page.locator('#befehl')).toHaveCount(0)
  await expect(page.getByRole('navigation', { name: 'Startseite' }).getByRole('link', { name: /^Zu erledigen/ })).toBeVisible()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(/, Erika$/)
  await expect(page.getByTestId('karten-einrichtung')).toBeVisible()
  // a route under its pfad (a running conversation) is the extension's whole page
  await page.goto('/#/startseite/x/7')
  await expect(page.getByTestId('ext')).toHaveText('/startseite/x/7')
  await expect(page.getByRole('navigation', { name: 'Startseite' })).toHaveCount(0)
  // the entry: in the sidebar on a desktop, under Mehr on the phone, with its count
  if (page.viewportSize()!.width < 700) await page.goto('/#/mehr')
  const eintrag = page.getByRole('link', { name: /Beispiele/ }).first()
  await expect(eintrag).toContainText('3')
  await eintrag.click()
  await expect(page.getByTestId('ext')).toHaveText('/beispiele')
  await a11y(page)
})

test('ohne Erweiterung bleibt das Feld der Startseite das der App', async ({ page }) => {
  await konto(page, { mandant: 'Ohne Feld Muster GmbH' })
  await page.goto('/#/startseite')
  await expect(page.getByTestId('ext')).toHaveCount(0)
  await page.goto('/#/startseite/x/7')
  await expect(page.getByRole('heading', { name: 'Diese Seite gibt es nicht' })).toBeVisible()
})

test('Sichtbarkeit je Mandant: nach dem Wechsel fragt die App die Seiten der Erweiterung neu @desktop', async ({ page }) => {
  // the entry exists only for the Mandant named Eins: its query needs the Mandant header
  const modul = `export default {
    seiten: [{ pfad: 'beispiele', ort: 'navigation', titel: { de: 'Beispiele', en: 'Examples' },
      visible: (k) => k.call('queries', 'mandant.get', {}).then((m) => m.display_name === 'Eins Muster GmbH') }],
    zeigen() {},
  }`
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: modul }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), erweiterung: '/test-erweiterung.js' } })
  })
  const { mandant: eins } = await konto(page, { mandant: 'Eins Muster GmbH' })
  await api(page.request, 'commands', 'mandant.create', { display_name: 'Zwei Muster UG', mandantenart: 'juristische_person', rechtsform: 'gmbh' })
  await page.goto('/#/startseite')
  await page.evaluate((id) => localStorage.setItem('decuma.mandant', id!), eins)
  await page.reload()
  const eintrag = page.getByRole('navigation', { name: 'Navigation' }).first().getByRole('link', { name: 'Beispiele' })
  await expect(eintrag).toBeVisible()
  await page.getByRole('button', { name: /^Mandant: / }).click()
  await page.getByRole('option', { name: 'Zwei Muster UG' }).click()
  await expect(eintrag).toHaveCount(0)
})
