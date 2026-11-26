// Year-end 1 in the browser (#131), following the prototype routes #/auswertungen/anlagen and
// #/steuern/jahresabschluss/:jahr: on the seed muster-gmbh-jahresabschluss (the year 2026 ready to
// close) an Anlage from its purchase, its useful life changed, an Abgang with its Rückfrage, the
// closing entries with the taxes last, aufstellen, Feststellung, Offenlegung, the checks with their
// items, the lock confirmed with a reason while a check is open, and the Berichtigung. The figures
// are proven by the instance's tests; this proves the path a person walks. Every worker has its own instance at a fixed clock; every test runs at 390 and 1280 px.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, keinQuerscrollen } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-02-15T10:00:00Z'

const test = basis.extend<object, { instanz: string }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', UHR], {}, 'muster-gmbh-jahresabschluss')
      await use(i.url)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz),
})

async function muster(page: Page) {
  await page.clock.setFixedTime(new Date(UHR))
  const r = await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.liste')
  return m.body.zeilen[0].mandant_id as string
}

test('Jahresabschluss: Anlage aus dem Kauf, Abgang mit Rückfrage, Abschlussbuchungen, aufstellen, feststellen, offenlegen, festschreiben, Berichtigung', async ({ page }) => {
  test.setTimeout(180_000)
  const mandant = await muster(page)
  const h = { 'Decuma-Mandant': mandant }

  // Anlagenverzeichnis: the purchase without an entry is the next step.
  await page.goto('/#/auswertungen/anlagen')
  await expect(page.locator('.naechster')).toContainText('Server')
  await keinQuerscrollen(page)
  await a11y(page)
  await page.locator('.naechster').getByRole('link', { name: 'Eintrag anlegen' }).click()
  const neu = page.getByRole('dialog')
  await neu.getByLabel('Art der Anlage').selectOption('computerhardware')
  await expect(neu.getByText('Vorschlag: 1 Jahr')).toBeVisible()
  await neu.getByLabel('Jahre').fill('3')
  await neu.getByLabel('Begründung der Nutzungsdauer').fill('Einsatz im Betrieb drei Jahre')
  await neu.getByRole('button', { name: 'Eintrag anlegen' }).click()
  await expect(page).toHaveURL(/#\/auswertungen\/anlagen\/[0-9a-f-]{36}/)
  const blatt = page.getByRole('dialog')
  await expect(blatt.locator('[data-code="nutzungsdauer_weicht_ab"]')).toBeVisible()

  // The useful life changes with a reason; the plan of the first year follows (3.000 / 4 x 6/12).
  await blatt.getByRole('button', { name: 'Nutzungsdauer ändern' }).click()
  await blatt.getByLabel('Jahre').fill('4')
  await blatt.getByLabel('Begründung').fill('länger im Einsatz')
  await blatt.getByRole('button', { name: 'Speichern' }).click()
  await expect(blatt.getByRole('table', { name: 'Abschreibungsplan' }).getByRole('row').filter({ hasText: '2026' })).toContainText('375,00 €')

  // The Abgang asks how the share of the year is counted, with no answer chosen.
  await blatt.getByLabel('Tag des Abgangs').fill('2026-10-15')
  await blatt.getByLabel('Erlös ohne Umsatzsteuer').fill('2000,00')
  await blatt.getByRole('button', { name: 'Abgang erfassen' }).click()
  const zeit = blatt.getByRole('group', { name: 'Wie wird die Abschreibung des Jahres bis zum Abgang gerechnet?' })
  await expect(zeit.getByRole('radio')).toHaveCount(3)
  for (const r of await zeit.getByRole('radio').all()) await expect(r).not.toBeChecked()
  await expect(blatt.getByRole('button', { name: 'Abgang erfassen' })).toBeDisabled()
  await zeit.getByLabel(/nach Monaten, mit dem Monat des Abgangs/).check()
  await blatt.getByRole('button', { name: 'Abgang erfassen' }).click()
  await expect(blatt.locator('[data-code="abgang_von_hand_buchen"]')).toBeVisible()
  await a11y(page)
  await blatt.getByRole('button', { name: 'Schließen' }).click()

  // Abschlussbuchungen: the taxes wait until the rest is posted; the asked amounts are given.
  await page.goto('/#/steuern/jahresabschluss/2026/buchungen')
  await expect(page.getByTestId('ab-koerperschaftsteuer')).toContainText('rechnet mit')
  await page.getByLabel('Betrag').fill('1.500,00')
  await page.getByRole('button', { name: 'Angeben' }).first().click()
  await expect(page.getByTestId('ab-rueckstellung_abschlusskosten')).toContainText('1.500,00 €')
  await page.getByLabel('Hebesatz in Prozent').fill('400')
  await page.getByRole('button', { name: 'Angeben' }).click()
  await page.getByRole('button', { name: /Alle berechneten übernehmen \(\d\)/ }).click()
  await expect(page.getByTestId('ab-abschreibung')).toContainText('gebucht')
  for (const s of ['rueckstellung_abschlusskosten', 'gewerbesteuer', 'koerperschaftsteuer', 'solidaritaetszuschlag']) {
    await page.getByTestId(`ab-${s}`).getByRole('button', { name: 'Übernehmen' }).click()
    await expect(page.getByTestId(`ab-${s}`)).toContainText('gebucht')
  }
  await keinQuerscrollen(page)
  await a11y(page)

  // Bilanz und GuV: the two notes only the person knows, then aufstellen.
  await page.getByRole('navigation', { name: 'Schritte des Jahresabschlusses' }).getByRole('link', { name: 'Bilanz und GuV' }).click()
  await page.getByRole('button', { name: 'Keine' }).first().click()
  await expect(page.getByRole('button', { name: 'Keine' })).toHaveCount(1)
  await page.getByRole('button', { name: 'Keine' }).click()
  await expect(page.getByRole('button', { name: 'Keine' })).toHaveCount(0)
  await page.getByRole('button', { name: 'Jahresabschluss aufstellen' }).click()
  await expect(page.getByTestId('aufgestellt')).toContainText('Fassung 1')
  await keinQuerscrollen(page)
  await a11y(page)

  // Feststellung, then Offenlegung; a Kleinstkapitalgesellschaft may deposit.
  await page.goto('/#/steuern/jahresabschluss/2026/feststellen')
  await page.getByLabel('Tag des Beschlusses').fill('2027-02-15')
  await page.getByRole('button', { name: 'Feststellung vermerken' }).click()
  await expect(page.getByTestId('festgestellt')).toContainText('15.02.2027')
  await page.goto('/#/steuern/jahresabschluss/2026/uebermitteln')
  await page.getByLabel('Hinterlegung').check()
  await page.getByLabel('Tag der Übermittlung').fill('2027-02-15')
  await page.getByRole('button', { name: 'Offenlegung vermerken' }).click()
  await expect(page.getByTestId('offengelegt')).toBeVisible()

  // The checks list what differs with its next step: the Abgang of the Server is not booked.
  await page.goto('/#/steuern/jahresabschluss/2026/vorbereiten')
  await expect(page.getByTestId('pruefung-anlagen')).toContainText('Abgang am 15.10.2026')
  await expect(page.getByTestId('pruefung-anlagen')).toContainText('Nächster Schritt:')
  await keinQuerscrollen(page)
  await a11y(page)

  // The lock, by a person, with the open check confirmed and its reason; then a Buchung dated in
  // the year is refused with the next step.
  await page.goto('/#/steuern/jahresabschluss/2026/jahreswechsel')
  await page.getByRole('button', { name: 'Jahr 2026 festschreiben' }).click()
  const fest = page.getByRole('dialog', { name: 'Das Jahr 2026 festschreiben?' })
  await expect(fest.getByText(/Noch offene Prüfungen/)).toBeVisible()
  await expect(fest.getByRole('button', { name: 'Jahr 2026 festschreiben' })).toBeDisabled()
  await fest.getByTestId('fest-bestaetigt').check()
  await expect(fest.getByRole('button', { name: 'Jahr 2026 festschreiben' })).toBeDisabled()
  await fest.getByLabel('Grund').fill('Der Abgang des Servers wird im Februar gebucht')
  await a11y(page)
  await fest.getByRole('button', { name: 'Jahr 2026 festschreiben' }).click()
  await expect(page.getByTestId('fest-bestaetigung')).toContainText('Der Abgang des Servers wird im Februar gebucht')
  await expect(page.getByTestId('saldenvortrag')).toBeVisible()
  await expect(page.getByText('gebucht', { exact: true })).toBeVisible()
  await expect(page.getByText('festgeschrieben', { exact: true })).toBeVisible()
  await keinQuerscrollen(page)
  await a11y(page)
  const b = await api(page.request, 'commands', 'buchung.buchen', { datum: '2026-12-20', text: 'Muster', zeilen: [{ konto: '6310', seite: 'soll', betrag: '1.00' }, { konto: '1800', seite: 'haben', betrag: '1.00' }], eigenbeleg: { begruendung: 'Test', empfaenger: 'Muster', zweck: 'Muster' } }, h)
  expect(b.status).toBe(409)
  expect(b.body.next_step).toContain('Berichtigung')

  // A locked year is read-only; the Berichtigung begins with a reason.
  await page.goto('/#/steuern/jahresabschluss/2026/buchungen')
  await expect(page.getByTestId('gesperrt')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Übernehmen' })).toHaveCount(0)
  await page.goto('/#/steuern/jahresabschluss/2026/jahreswechsel')
  await page.getByLabel('Grund der Berichtigung').fill('Rechnung vom Juni nicht gebucht')
  await page.getByRole('button', { name: 'Berichtigung beginnen' }).click()
  await expect(page.getByText('Die Berichtigung läuft.', { exact: false })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Berichtigung abschließen' })).toBeVisible()
})

test('Jahresabschluss behält die Tabs von Steuern und den Pfad; Hinweise ist ein Tab; kein Text der Instanz mit Meldungsnamen', async ({ page }) => {
  await muster(page)
  await page.goto('/#/steuern/jahresabschluss/2026')
  const tabs = page.getByRole('navigation', { name: 'Steuern', exact: true })
  await expect(tabs.getByRole('link', { name: 'Jahresabschluss' })).toHaveAttribute('aria-current', 'page')
  await expect(tabs.getByRole('link', { name: 'Fristen' })).toBeVisible()
  await expect(page.getByRole('navigation', { name: 'Brotkrumen' })).toContainText('Meldungen')
  await expect(page.getByRole('heading', { level: 1 })).toContainText('Jahresabschluss 2026')
  await expect(page.locator('[role=alert]')).toHaveCount(0)
  expect(await page.locator('body').innerText()).not.toMatch(/is not a Meldung|ustva-<year>/)
  await keinQuerscrollen(page)
  await a11y(page)
  await tabs.getByRole('link', { name: 'Hinweise' }).click()
  await expect(page).toHaveURL(/#\/steuern\/hinweise$/)
  await expect(page.getByTestId('hinweise').or(page.getByTestId('hinweise-leer'))).toBeVisible()
  await a11y(page)
  // the group of the yearly returns with state, amount and next step
  await page.goto('/#/steuern/meldungen')
  await expect(page.getByRole('button', { name: /2026 · Jahresabschluss und Jahreserklärungen/ })).toBeVisible()
  await expect(page.getByTestId('zeile-ja-2026')).toContainText('Schritten')
  await keinQuerscrollen(page)
})

test('Vorbereiten: „Wird geladen“ bis die Prüfungen da sind, Steuerschlüssel nur in der Profi-Ansicht, englische Prüftexte mit englischen Beträgen', async ({ page }) => {
  const mandant = await muster(page)
  await page.route('**/v1/queries/abschluss.arbeitsmappe', async (r) => {
    await new Promise((ok) => setTimeout(ok, 1500))
    await r.continue()
  })
  await page.goto('/#/steuern/jahresabschluss/2026/vorbereiten')
  await expect(page.getByTestId('ja-laedt')).toBeVisible()
  const pruefungen = page.locator('[data-testid^="pruefung-"]')
  await expect(pruefungen.first()).toBeVisible()
  await expect(page.getByTestId('ja-laedt')).toHaveCount(0)
  await expect(page.locator('main')).not.toContainText(/\b[A-Z]+_[A-Z0-9_]+\b/)
  await expect(page.getByTestId('pruefung-schluessel')).toHaveCount(0)
  // Profi-Ansicht on (remembered per Account in the browser; on the phone its switch sits in the closed menu)
  const konto = (await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: 'muster-passwort-2026' })).body.account_id // synthetic seed password, leakguard: allow
  await page.evaluate((id) => localStorage.setItem(`decuma.profi.${id}`, '1'), konto)
  await page.reload()
  await expect(page.getByTestId('pruefung-schluessel').first()).toHaveText(/^[A-Z]+_[A-Z0-9_]+$/)
  const am = (await api(page.request, 'queries', 'abschluss.arbeitsmappe', { jahr: 2026 }, { 'Decuma-Mandant': mandant, 'Accept-Language': 'en' })).body
  const texte = am.pruefungen.flatMap((p: { text: string; posten: string[] }) => [p.text, ...p.posten]).join('\n')
  // every amount in English format with its currency: "EUR 1,379.10", never "1.379,10" or "5000.00"
  expect(texte).not.toMatch(/\d\.\d{3},\d{2}/)
  const betraege = [...texte.matchAll(/(EUR )?-?\d[\d,]*\.\d{2}\b/g)]
  expect(betraege.length).toBeGreaterThan(0)
  expect(betraege.filter((m) => !m[1]).map((m) => m[0])).toEqual([])
})
