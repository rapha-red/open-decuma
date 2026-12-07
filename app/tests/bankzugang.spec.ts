// Bankzugang (#42, ADR 0058) in the browser against the consent fake of `decuma dev`, whose bank
// sends the account holder straight back to /bank/callback: connect from the Bankumsatz table
// through the bank picker, the counts of the first read with the bank's answer gone from the
// address, the status on the Bank sheet, "Jetzt abrufen" within and after 5 minutes, the end of
// the consent approaching with "Neu verbinden", and "Trennen" with its confirmation. The instance
// of this file runs with its clock set and without the unattended runner.
import { test as basis, expect, a11y, api, konto, faktorAn, totp, PASSWORT } from './hilfe'
import { starte } from './instanz'

const START = '2026-03-02T09:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', START], { DECUMA_BANK_CONSENT: 'fake', DECUMA_BANK_SYNC: 'off' })
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

/** An obviously invented IBAN (check digits 00), built at runtime. */
const iban = (n: number) => `DE00${String(n).padStart(18, '0')}`

test('Bankzugang: Bank verbinden aus den Bankumsätzen, Rückkehr mit den Zahlen, Status, Jetzt abrufen, Neu verbinden, Trennen @desktop', async ({ page, instanz }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  const { email, mandant } = await konto(page, { mandant: 'Muster GmbH' })
  // The Bankzugang needs the second factor with a current code (step-up, ADR 0036).
  const geheimnis = await faktorAn(page.request)
  const h = { 'Decuma-Mandant': mandant! }
  // The bank's account: one line before the bookkeeping start (2026-01-01), one after.
  const konto1 = {
    account: { identification_hash: 'hash-1', uid: 'uid-1', iban: iban(1), currency: 'EUR', name: 'Geschäftskonto', cash_account_type: 'CACC' },
    opening_balance: { date: '2025-12-01', amount: '1000.00' },
    transactions: [
      { booking_date: '2025-12-15', amount: '-50.00', name: 'Beispiel AG', reference_text: 'Vor dem Beginn', bank_reference: 'R1' },
      { booking_date: '2026-02-10', amount: '119.00', name: 'Kunde Muster', reference_text: 'Rechnung 1', bank_reference: 'R2' },
    ],
  }
  expect((await page.request.put('/dev/bank_consent', { data: konto1 })).status()).toBe(200)

  // Logos: the provider lists two, one of them an address with no image behind it; the instance
  // copies them and the app shows the copy (nothing stubbed between browser and instance).
  for (const [name, pfad] of [['Musterbank', '/favicon-32.png'], ['Geschäftsbank Muster', '/nicht-da.png']])
    expect((await page.request.put('/dev/bank_consent/logo', { data: { name, url: new URL(pfad, instanz).href } })).status()).toBe(200)

  // The empty Bankumsatz table leads to the picker; Germany and Geschäftskonto are preselected.
  await page.goto('/#/ausgaben/zahlungen')
  await page.getByTestId('bank-cta').getByRole('link', { name: 'Bank verbinden' }).click()
  const wahl = page.getByRole('dialog', { name: 'Bank verbinden' })
  await expect(wahl.getByLabel('Land')).toHaveValue('DE')
  await expect(wahl.getByRole('button', { name: 'Geschäftskonto' })).toHaveAttribute('aria-pressed', 'true')
  await expect(wahl.getByRole('button', { name: 'Geschäftsbank Muster', exact: true })).toBeVisible()
  await expect(wahl.getByRole('button', { name: 'Privatbank Beispiel', exact: true })).toHaveCount(0)
  await expect(wahl.getByRole('button', { name: 'Musterbank', exact: true }).locator('img')).toHaveJSProperty('naturalWidth', 32)
  await expect(wahl.getByRole('button', { name: 'Geschäftsbank Muster', exact: true }).locator('.logo')).toHaveText('GM')
  await expect(wahl.getByRole('button', { name: 'Beispielbank', exact: true }).locator('.logo')).toHaveText('B')
  await wahl.getByLabel('Bank suchen').fill('muster')
  await expect(wahl.getByRole('button', { name: 'Beispielbank', exact: true })).toHaveCount(0)
  await wahl.getByRole('button', { name: 'Musterbank', exact: true }).click()
  await expect(wahl.getByText('Decuma schickt dich jetzt zu Musterbank.')).toBeVisible()
  await a11y(page)

  // The bank opens in a new tab (owner 2026-12-07), Decuma stays here; the fake bank sends the
  // account holder back at once: code and state leave the address.
  const [tab] = await Promise.all([page.context().waitForEvent('page'), wahl.getByRole('button', { name: 'Weiter zu Musterbank' }).click()])
  await expect(tab.getByRole('heading', { name: 'Musterbank ist verbunden' })).toBeVisible()
  expect(new URL(tab.url()).search).toBe('')
  expect(tab.url()).toMatch(/\/#\/bank\/callback$/)
  await expect(tab.getByTestId('bank-ergebnis')).toHaveText('1 neu, 0 bekannt, 1 vor Buchhaltungsbeginn')
  await expect(tab.getByText(/fake-code|state=/)).toHaveCount(0)
  await a11y(tab)
  // A reload completes nothing twice.
  await tab.reload()
  await expect(tab.getByText('Gerade liegt keine Antwort einer Bank vor.', { exact: false })).toBeVisible()
  await tab.close()
  // This tab sees the Bankzugang turn active.
  await expect(wahl.getByRole('status')).toHaveText(/Musterbank ist verbunden\./)
  await expect(wahl.getByRole('button', { name: /Musterbank/ })).toHaveCount(0)

  // The Bank sheet: Aktiv with the last and the next fetch; a second read within 5 minutes waits.
  await page.getByRole('link', { name: 'Zu den Bankkonten' }).click()
  const bank = page.getByRole('dialog', { name: 'Bank', exact: true })
  const zugang = bank.getByTestId('bankzugang')
  await expect(zugang).toContainText('Musterbank')
  await expect(zugang).toContainText('Aktiv')
  await expect(zugang).toContainText('Letzter Abruf')
  await zugang.getByRole('button', { name: 'Jetzt abrufen' }).click()
  await expect(bank.getByRole('alert')).toContainText('vor weniger als 5 Minuten')
  expect((await page.request.put('/dev/clock', { data: { time: '2026-03-02T09:10:00Z' } })).status()).toBe(200)
  await zugang.getByRole('button', { name: 'Jetzt abrufen' }).click()
  await expect(page.locator('.toast-region')).toContainText('Abgerufen: 0 neu')
  await expect(bank.getByRole('alert')).toHaveCount(0)

  // 172 days later the consent ends within 14 days: "Läuft ab am", one click to renew.
  await page.goto('about:blank')
  expect((await page.request.put('/dev/clock', { data: { time: '2026-08-21T09:00:00Z' } })).status()).toBe(200)
  expect((await api(page.request, 'commands', 'session.sign_in', { email, password: PASSWORT, code: totp(geheimnis, Date.parse('2026-08-21T09:00:00Z')) })).status).toBe(200)
  await page.goto('/#/ausgaben/zahlungen')
  const zeile = page.getByTestId('bankzugang')
  await expect(zeile).toContainText('Läuft ab am')
  await expect(zeile).toContainText('Verbinde neu')
  await zeile.getByRole('link', { name: 'Neu verbinden' }).click()
  const neu = page.getByRole('dialog', { name: 'Bankzugang neu verbinden' })
  const [tab2] = await Promise.all([page.context().waitForEvent('page'), neu.getByRole('button', { name: 'Weiter zu Musterbank' }).click()])
  await expect(tab2.getByRole('heading', { name: 'Musterbank ist verbunden' })).toBeVisible()
  await expect(tab2.getByText('Abruf seit dem letzten Mal')).toBeVisible()
  await tab2.close()

  // Trennen asks first; the Bankkonto and its Bankumsätze stay, the table offers "Bank verbinden" again.
  await page.getByRole('link', { name: 'Zu den Bankkonten' }).click()
  await expect(bank.getByTestId('bankzugang')).toHaveCount(1)
  await bank.getByTestId('bankzugang').getByRole('button', { name: /Trennen/ }).click()
  const frage = page.getByRole('dialog', { name: 'Bankzugang zu Musterbank trennen?' })
  await expect(frage).toContainText('Deine Bankkonten und alle bisherigen Umsätze bleiben.')
  await frage.getByRole('button', { name: 'Trennen' }).click()
  await expect(page.locator('.toast-region')).toContainText('Bankzugang zu Musterbank getrennt.')
  await expect(bank.getByTestId('bankzugang')).toHaveCount(0)
  const umsaetze = await api(page.request, 'queries', 'bank_transaction.list', {}, h)
  expect(umsaetze.body.rows.length).toBeGreaterThan(0)
  await page.goto('/#/ausgaben/zahlungen')
  await expect(page.getByTestId('bank-cta')).toBeVisible()

  // A bank answer for another Mandant is not completed here, and the app does not switch to it.
  await page.goto('/bank/callback?state=00000000-0000-4000-8000-000000000000.x.y&code=c')
  await expect(page.getByRole('alert')).toContainText('jemand anderes oder ein anderer Mandant begonnen')
  await expect(page.getByRole('heading', { name: 'Der Bankzugang wurde nicht eingerichtet' })).toBeVisible()
})

test('Bankzugang: lässt die Richtlinie bank_connection.start auf dem Mandanten nicht zu, führt kein Weg zur Bankauswahl @desktop', async ({ page }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  const { email, mandant } = await konto(page, { mandant: 'Beispiel GmbH' })
  const geheimnis = await faktorAn(page.request)
  const h = { 'Decuma-Mandant': mandant! }
  const konto2 = {
    account: { identification_hash: 'hash-2', uid: 'uid-2', iban: iban(2), currency: 'EUR', name: 'Geschäftskonto', cash_account_type: 'CACC' },
    opening_balance: { date: '2025-12-01', amount: '0.00' },
    transactions: [],
  }
  expect((await page.request.put('/dev/bank_consent', { data: konto2 })).status()).toBe(200)
  const s = await api(page.request, 'commands', 'bank_connection.start', { aspsp_name: 'Musterbank', aspsp_country: 'DE', psu_type: 'business' }, h)
  const q = new URL(s.body.url).searchParams
  expect((await api(page.request, 'commands', 'bank_connection.complete', { state: q.get('state'), code: q.get('code') }, h)).status).toBe(200)
  const kontonummer = (await api(page.request, 'queries', 'bank_account.list', {}, h)).body.bank_accounts[0].konto
  // The consent ends within 14 days: with the start allowed this offers "Neu verbinden".
  expect((await page.request.put('/dev/clock', { data: { time: '2026-08-21T09:00:00Z' } })).status()).toBe(200)
  expect((await api(page.request, 'commands', 'session.sign_in', { email, password: PASSWORT, code: totp(geheimnis, Date.parse('2026-08-21T09:00:00Z')) })).status).toBe(200)

  // The installation's policy keeps bank_connection.start from this Mandant: access.commands omits it.
  await page.route('**/v1/queries/access.commands', async (route) => {
    const res = await route.fetch()
    const namen: string[] = await res.json()
    await route.fulfill({ response: res, json: namen.filter((n) => n !== 'bank_connection.start') })
  })
  await page.goto('/#/ausgaben/zahlungen')
  const zeile = page.getByTestId('bankzugang')
  await expect(zeile).toContainText('Läuft ab am')
  // The line tells the fact, not "Verbinde neu", which this person cannot do here.
  await expect(zeile).toContainText('Die Zustimmung bei der Bank endet in')
  await expect(zeile).not.toContainText('Verbinde neu')
  await expect(zeile.getByRole('button', { name: 'Jetzt abrufen' })).toBeVisible()
  const verbinden = page.getByRole('link', { name: /^(Bank verbinden|Neu verbinden)$/ })
  await expect(verbinden).toHaveCount(0)
  await page.goto(`/#/auswertungen/kontenplan/${kontonummer}`)
  await expect(page.getByTestId('bankzugang')).toContainText('Läuft ab am')
  await expect(verbinden).toHaveCount(0)
  await page.goto('/#/konto/unternehmen/bank')
  await expect(page.getByRole('dialog', { name: 'Bank', exact: true }).getByTestId('bankzugang')).toContainText('Musterbank')
  await expect(verbinden).toHaveCount(0)
  // The picker's own address shows the Bank sheet, not the picker.
  await page.goto('/#/konto/unternehmen/bank/verbinden')
  await expect(page.getByRole('dialog', { name: 'Bank', exact: true })).toBeVisible()
  await expect(page.getByRole('dialog', { name: 'Bank verbinden' })).toHaveCount(0)

  // Allowed again: the same screens offer it.
  await page.unroute('**/v1/queries/access.commands')
  await page.goto('/#/ausgaben/zahlungen')
  await page.reload()
  await expect(page.getByTestId('bankzugang').getByRole('link', { name: 'Neu verbinden' })).toBeVisible()
  await page.goto('/#/konto/unternehmen/bank')
  await expect(page.getByRole('dialog', { name: 'Bank', exact: true }).getByRole('link', { name: 'Bank verbinden' })).toBeVisible()
})

test('Bankzugang: eine Rückkehr ohne Bankzugang zeigt die Hinweise der Antwort über "Erneut versuchen" @desktop', async ({ page }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  const { mandant } = await konto(page, { mandant: 'Hinweis GmbH' })
  await faktorAn(page.request)
  const s = await api(page.request, 'commands', 'bank_connection.start', { aspsp_name: 'Musterbank', aspsp_country: 'DE', psu_type: 'business' }, { 'Decuma-Mandant': mandant! })
  const state = new URL(s.body.url).searchParams.get('state')!
  // A wrapper of the consent port adds its reason to the failed Bankzugang as a warning.
  const hinweis = 'Die Bestätigung bei deiner Bank ist noch nicht abgeschlossen. Verbinde noch einmal.'
  await page.route('**/v1/commands/bank_connection.complete', async (route) => {
    const res = await route.fetch()
    const r = await res.json()
    r.warnings = [...(r.warnings ?? []), { code: 'provider_hint', text: hinweis }]
    await route.fulfill({ response: res, json: r })
  })
  // The fake refuses this code: the Bankzugang ends failed.
  await page.goto(`/bank/callback?state=${encodeURIComponent(state)}&code=refused`)
  await expect(page.getByRole('heading', { name: 'Der Bankzugang wurde nicht eingerichtet' })).toBeVisible()
  const hinweise = page.getByRole('status').filter({ hasText: hinweis })
  await expect(hinweise).toBeVisible()
  // The Command's own "not set up" is the heading already; the warning sits above the actions.
  await expect(page.locator('[data-code="bank_connection_failed"]')).toHaveCount(0)
  const oben = await hinweise.boundingBox()
  const nochmal = await page.getByRole('link', { name: 'Erneut versuchen' }).boundingBox()
  expect(oben!.y).toBeLessThan(nochmal!.y)
  await a11y(page)
})

test('Bankzugang: kommt die Bank nach 15 Minuten zurück und wird der Code abgebrochen, bleibt ihre Antwort für "Mit Code fortsetzen" @desktop', async ({ page }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  const { mandant } = await konto(page, { mandant: 'Spät GmbH' })
  await faktorAn(page.request)
  const s = await api(page.request, 'commands', 'bank_connection.start', { aspsp_name: 'Musterbank', aspsp_country: 'DE', psu_type: 'business' }, { 'Decuma-Mandant': mandant! })
  const state = new URL(s.body.url).searchParams.get('state')!
  await page.request.put('/dev/clock', { data: { time: '2026-03-02T09:16:00Z' } })
  await page.goto(`/bank/callback?state=${encodeURIComponent(state)}&code=refused`)
  const prompt = page.getByRole('dialog', { name: 'Mit Code bestätigen' })
  await prompt.getByRole('button', { name: 'Abbrechen' }).click()
  await expect(prompt).toBeHidden()
  await page.getByRole('button', { name: 'Mit Code fortsetzen' }).click()
  await expect(prompt).toBeVisible()
})

test('Bankzugang: ein vorbereitender Schritt des Anbieters läuft im neuen Tab, danach geht derselbe Tab von selbst zur Bank @desktop', async ({ page }) => {
  await page.request.put('/dev/clock', { data: { time: START } })
  await konto(page, { mandant: 'Vorbereitung GmbH' })
  await faktorAn(page.request)
  const konto2 = {
    account: { identification_hash: 'hash-2', uid: 'uid-2', iban: iban(2), currency: 'EUR', name: 'Geschäftskonto', cash_account_type: 'CACC' },
    opening_balance: { date: '2025-12-01', amount: '10.00' },
  }
  expect((await page.request.put('/dev/bank_consent', { data: konto2 })).status()).toBe(200)
  // The next start answers a preparing step (a page without a way back); the provider cannot tell yet.
  expect((await page.request.put('/dev/bank_consent/prepare', { data: { starts: 1, prepared: 'pending' } })).status()).toBe(200)
  await page.goto('/#/konto/unternehmen/bank/verbinden')
  const wahl = page.getByRole('dialog', { name: 'Bank verbinden' })
  await wahl.getByRole('button', { name: 'Musterbank', exact: true }).click()
  const [tab] = await Promise.all([page.context().waitForEvent('page'), wahl.getByRole('button', { name: 'Weiter zu Musterbank' }).click()])
  await expect(tab.getByRole('heading', { name: 'Vorbereitender Schritt des Fake-Anbieters' })).toBeVisible()
  await expect(wahl.getByRole('status')).toHaveText(/zuerst bei Musterbank den Zugang für den Bankdienst/)
  // Pending is never "done": the tab stays where it is.
  await page.waitForTimeout(3500)
  await expect(tab.getByRole('heading', { name: 'Vorbereitender Schritt des Fake-Anbieters' })).toBeVisible()
  // Done: this tab starts again and sends the same tab on to the bank, which comes back to Decuma.
  expect((await page.request.put('/dev/bank_consent/prepare', { data: { prepared: 'ready' } })).status()).toBe(200)
  await expect(tab.getByRole('heading', { name: 'Musterbank ist verbunden' })).toBeVisible({ timeout: 15_000 })
  expect(page.context().pages()).toHaveLength(2)
  await expect(wahl.getByRole('status')).toHaveText(/Musterbank ist verbunden\./, { timeout: 15_000 })
  expect((await page.request.put('/dev/bank_consent/prepare', { data: { prepared: 'unknown' } })).status()).toBe(200)
})
