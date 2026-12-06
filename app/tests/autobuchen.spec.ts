// "Automatisch buchen ab Konfidenz" (ADR 0062) under Konto > Automatisierung: on for a new Mandant,
// the Inhaber sets a threshold and the amount limit with his second factor.
import { test, expect, a11y, keinQuerscrollen, konto, faktorAn } from './hilfe'

test('Automatisch buchen: an für einen neuen Mandanten, der Inhaber setzt Schwelle und Grenze', async ({ page }, info) => {
  await konto(page, { mandant: 'Muster GmbH' })
  await faktorAn(page.request)
  await page.goto('/#/konto/automatisierung')
  const s = page.getByTestId('auto-booking')
  await expect(s.getByRole('heading', { name: 'Automatisch buchen ab Konfidenz' })).toBeVisible()
  await expect(s.getByRole('switch', { name: 'Automatisch buchen' })).toBeChecked()
  await expect(s.getByText('Keine Kalibrierung')).toBeVisible()
  await expect(s.getByLabel(/Bruttobetrag je Beleg/)).toHaveValue('1000.00')
  await s.getByLabel(/Kategorie einer Belegzeile/).fill('97,5')
  await s.getByLabel(/Bruttobetrag je Beleg/).fill('500')
  await s.getByRole('button', { name: 'Speichern' }).click()
  await expect(page.getByText('Gespeichert.')).toBeVisible()
  await expect(s.getByLabel(/Kategorie einer Belegzeile/)).toHaveValue('97.5')
  await expect(s.getByLabel(/Bruttobetrag je Beleg/)).toHaveValue('500.00')
  await expect(s.getByText(/Zuletzt geändert am/)).toBeVisible()
  await a11y(page)
  await keinQuerscrollen(page)
  if (process.env.UI_CHECK) await s.screenshot({ path: `${process.env.UI_CHECK}/${info.project.name}-auto-booking.png` })
})
