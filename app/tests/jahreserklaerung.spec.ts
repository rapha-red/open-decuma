// Year-end 2b in the browser (#132): the yearly returns as Meldungen on the seed
// muster-gmbh-jahresabschluss. The figures are proven by the instance's tests; this proves the path a
// person walks: the Umsatzsteuererklärung with its Abstimmung, the Körperschaftsteuererklärung that
// waits for the Jahresabschluss, answers its question, is released with the second factor and gets
// its Transferticket, the Gewerbesteuererklärung, the E-Bilanz, the adviser setting that moves the
// Frist. Every test runs at 390 and 1280 px; synthetic data only.
import type { Page } from '@playwright/test'
import { test as basis, expect, a11y, api, keinQuerscrollen, stepUp } from './hilfe'
import { starte } from './instanz'

const UHR = '2027-02-15T10:00:00Z'
const PW = 'muster-passwort-2026' // synthetic seed password, leakguard: allow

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

const shot = async (page: Page, name: string, projekt: string) => {
  const dir = process.env.DECUMA_SHOTS
  if (dir) await page.screenshot({ path: `${dir}/${projekt}-${name}.png`, fullPage: true })
}

async function muster(page: Page) {
  await page.clock.setFixedTime(new Date(UHR))
  const r = await api(page.request, 'commands', 'sitzung.anmelden', { email: 'erika.muster@example.com', passwort: PW })
  expect(r.status).toBe(200)
  const m = await api(page.request, 'queries', 'mandant.liste')
  return { 'Decuma-Mandant': m.body.zeilen[0].mandant_id as string }
}

/** Year-end 1 through the API: the purchase as Anlage, the asked amounts, the closing entries, aufstellen. */
async function aufgestellt(page: Page, h: Record<string, string>) {
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  const jahr = { jahr: 2026 }
  const a = (await api(page.request, 'queries', 'anlage.liste', jahr, h)).body
  for (const k of a.offene_kaeufe) ok(await api(page.request, 'commands', 'anlage.anlegen', { buchung_id: k.buchung_id, bezeichnung: 'Server', lieferung: '2026-07-01', jahre: 3, herkunft: 'eigene_schaetzung', begruendung: 'Einsatz im Betrieb drei Jahre' }, h))
  for (const [s, w] of [['rueckstellung_abschlusskosten', { betrag: '1500.00' }], ['hebesatz', { prozent: '400' }], ['haftungsverhaeltnisse', { keine: true }], ['vorschuesse_geschaeftsfuehrer', { keine: true }]] as const)
    ok(await api(page.request, 'commands', 'abschluss.angabe', { jahr: 2026, schluessel: s, wert: w }, h))
  ok(await api(page.request, 'commands', 'abschlussbuchung.uebernehmen', jahr, h))
  for (const s of ['rueckstellung_abschlusskosten', 'gewerbesteuer', 'koerperschaftsteuer', 'solidaritaetszuschlag']) ok(await api(page.request, 'commands', 'abschlussbuchung.uebernehmen', { jahr: 2026, schluessel: s }, h))
  ok(await api(page.request, 'commands', 'jahresabschluss.aufstellen', jahr, h))
}

test('Jahreserklärungen: Abstimmung, Wartezustand, Angabe, Freigabe mit zweitem Faktor, Transferticket, Gewerbesteuer, E-Bilanz, Berater verschiebt die Frist', async ({ page }, info) => {
  test.setTimeout(240_000)
  const h = await muster(page)
  const phone = info.project.name === 'phone'

  // Umsatzsteuererklärung: the year against the Voranmeldungen; the open months are named.
  await page.goto('/#/steuern/ust-2026')
  await expect(page.getByRole('heading', { name: 'Umsatzsteuererklärung 2026' })).toBeVisible()
  await expect(page.getByTestId('abstimmung')).toContainText('weder übermittelt noch als extern abgegeben vermerkt')
  await expect(page.getByTestId('frist')).toContainText('2027')
  await keinQuerscrollen(page)
  await a11y(page)
  await shot(page, 'ust-2026', info.project.name)

  // Körperschaftsteuererklärung before the Aufstellung: it waits, no Freigabe.
  await page.goto('/#/steuern/kst-2026')
  await expect(page.getByTestId('zustand')).toHaveText('wartet auf den Jahresabschluss')
  await expect(page.getByRole('button', { name: 'Prüfen und freigeben' })).toBeDisabled()
  await a11y(page)
  await shot(page, 'kst-wartet', info.project.name)

  await aufgestellt(page, h)

  // The question only the person can answer; the answer is entered on the screen.
  await page.goto('/#/steuern/meldungen')
  await page.goto('/#/steuern/kst-2026')
  const frage = page.getByTestId('rueckfragen')
  await expect(frage).toContainText('Verlustvortrag')
  await expect(page.getByRole('table')).toContainText('Jahresüberschuss')
  await keinQuerscrollen(page)
  await a11y(page)
  await shot(page, 'kst-rueckfrage', info.project.name)
  await frage.getByLabel('Betrag in Euro oder Wert').fill('0.00')
  await frage.getByLabel('Woher weißt du das?').fill('Neugründung 2026')
  await frage.getByRole('button', { name: 'Eintragen' }).click()
  await expect(page.getByTestId('rueckfragen')).toHaveCount(0)
  await expect(page.getByTestId('ergebnis')).toBeVisible()
  await shot(page, 'kst-bereit', info.project.name)

  // Freigabe: the values with the hash, the checks, then the second factor.
  await page.getByRole('link', { name: 'Prüfen und freigeben' }).click()
  await expect(page.getByTestId('hash')).toBeVisible()
  const knopf = page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' })
  await expect(knopf).toBeDisabled()
  const gesehen = page.getByLabel('Ich habe diese Punkte gesehen.')
  if (await gesehen.count()) await gesehen.check()
  await page.getByLabel(/Ich habe die Werte geprüft/).check()
  await keinQuerscrollen(page)
  await a11y(page)
  await shot(page, 'kst-freigabe', info.project.name)
  await knopf.click()
  await stepUp(page, PW)
  const blatt = page.getByTestId('eingabeblatt')
  await expect(blatt).toBeVisible()
  await expect(blatt.getByRole('button', { name: /kopieren/ }).first()).toBeVisible()
  await keinQuerscrollen(page)
  await shot(page, 'kst-eingabeblatt', info.project.name)
  await page.getByLabel('Transferticket').fill('et-2026-kst')
  await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
  await expect(page.getByTestId('transferticket')).toHaveText('et-2026-kst')
  await shot(page, 'kst-uebermittelt', info.project.name)

  // Gewerbesteuererklärung: its question, then ready.
  await page.goto('/#/steuern/gewst-2026')
  const g = page.getByTestId('rueckfragen')
  await expect(g).toContainText('Gewerbeverlust')
  await g.getByLabel('Betrag in Euro oder Wert').fill('0.00')
  await g.getByLabel('Woher weißt du das?').fill('Neugründung 2026')
  await g.getByRole('button', { name: 'Eintragen' }).click()
  await expect(page.getByTestId('rueckfragen')).toHaveCount(0)
  await keinQuerscrollen(page)
  await a11y(page)
  await shot(page, 'gewst-2026', info.project.name)

  // E-Bilanz: the checks of the run; it asks once whether the tax balance sheet differs.
  await page.goto('/#/steuern/ebilanz-2026')
  await expect(page.getByRole('heading', { name: 'E-Bilanz 2026' })).toBeVisible()
  await expect(page.getByTestId('rueckfragen')).toContainText('Steuerbilanz')
  await page.getByTestId('rueckfragen').getByRole('button', { name: 'Nein' }).first().click()
  await expect(page.getByTestId('kontrollen')).toContainText('Aktiva und Passiva sind gleich')
  await keinQuerscrollen(page)
  await a11y(page)
  await shot(page, 'ebilanz-2026', info.project.name)

  // The adviser setting moves the Frist of the yearly returns.
  await page.goto('/#/steuern/einstellungen')
  await expect(page.getByTestId('berater')).toContainText('Nicht eingestellt')
  await page.getByLabel('Gilt ab Steuerjahr').fill('2026')
  await page.getByRole('button', { name: 'Speichern', exact: true }).click()
  await expect(page.getByTestId('berater')).toContainText('Gilt ab Steuerjahr 2026')
  await shot(page, 'einstellungen', info.project.name)
  await page.goto('/#/steuern/gewst-2026')
  await expect(page.getByTestId('frist')).toContainText(/29\.\s?(02\.|Feb\.|Februar)\s?2028/)

  // the Geschäftspartner form carries the relation
  await page.goto('/#/ausgaben/lieferanten/neu')
  await expect(page.getByLabel('Beziehung zu dir')).toBeVisible()
  if (phone) await keinQuerscrollen(page)
})

test.describe('Einnahmenüberschussrechnung', () => {
  const eur = basis.extend<object, { instanz: string }>({
    instanz: [
      async ({}, use) => {
        const i = await starte(['--clock', UHR], {}, 'muster-freiberuflerin')
        await use(i.url)
        await i.stop()
      },
      { scope: 'worker' },
    ],
    baseURL: async ({ instanz }, use) => use(instanz),
  })
  eur('EÜR der Freiberuflerin: Zeilen der Anlage, Freigabe mit zweitem Faktor, Transferticket', async ({ page }, info) => {
    eur.setTimeout(120_000)
    await page.clock.setFixedTime(new Date(UHR))
    expect((await api(page.request, 'commands', 'sitzung.anmelden', { email: 'mia.muster@example.com', passwort: PW })).status).toBe(200)
    await page.goto('/#/steuern/euer-2026')
    await expect(page.getByRole('heading', { name: 'Einnahmenüberschussrechnung 2026' })).toBeVisible()
    await expect(page.getByRole('table')).toContainText('Gewinn')
    await expect(page.getByTestId('rueckfragen')).toHaveCount(0)
    await keinQuerscrollen(page)
    await a11y(page)
    await shot(page, 'euer-2026', info.project.name)
    await page.getByRole('link', { name: 'Prüfen und freigeben' }).click()
    await page.getByLabel(/Ich habe die Werte geprüft/).check()
    await page.getByRole('button', { name: 'Freigeben und Eingabeblatt öffnen' }).click()
    await stepUp(page, PW)
    await expect(page.getByTestId('eingabeblatt')).toBeVisible()
    await keinQuerscrollen(page)
    await shot(page, 'euer-eingabeblatt', info.project.name)
    await page.getByLabel('Transferticket').fill('et-2026-euer')
    await page.getByRole('button', { name: 'Als übermittelt vermerken' }).click()
    await expect(page.getByTestId('transferticket')).toHaveText('et-2026-euer')
    await a11y(page)
  })
})
