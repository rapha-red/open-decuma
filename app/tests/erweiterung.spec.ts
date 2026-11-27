// The generic hook for a build with more crates (`installation.links.erweiterung`): the app loads
// the ES module it names, shows its Konto tab to the Inhaber and its public page without sign-in.
// The open build has no extension; here a stand-in module is routed in.
import { test, expect, a11y, konto } from './hilfe'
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
  const modul = `export default { seiten: [], zeigen() {}, einschub(el, k) { if (k.ort === 'startseite.befehlsfeld') el.innerHTML = '<p data-testid="start-tarif">Dein Tarif ist Kostenlos.</p>' } }`
  await page.route('**/test-erweiterung.js', (r) => r.fulfill({ contentType: 'text/javascript', body: modul }))
  await page.route('**/v1/queries/installation.links', async (r) => {
    const echt = await r.fetch()
    await r.fulfill({ response: echt, json: { ...(await echt.json()), gehostet: true, erweiterung: '/test-erweiterung.js' } })
  })
  await konto(page, { mandant: 'Gehostet Muster GmbH' })
  await page.goto('/#/startseite')
  await expect(page.getByTestId('start-tarif')).toHaveText('Dein Tarif ist Kostenlos.')
})
