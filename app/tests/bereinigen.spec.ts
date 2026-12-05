// The one-off repair of questions left open on booked cases in the browser: the Inhaber sees in
// the Eingang that there is something to clean up, the sheet counts what closes by kind and that a
// recipient question stays open (a person answers it), confirms; a selection changed since the
// count closes nothing and is shown anew; after the run the entry is gone. Every booking
// settles its questions now, so the state of a case booked before is arranged in the database, as
// in work1.rs (`a_booking_withdraws_the_questions_it_answers`). Synthetic data only.
import { spawnSync } from 'node:child_process'
import { test as basis, expect, a11y, api, konto, einliefern, pdf } from './hilfe'
import { starte } from './instanz'

const test = basis.extend<object, { instanz: { url: string; db: string } }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', '2026-04-02T09:00:00Z'])
      await use(i)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz.url),
})

test('Rückfragen gebuchter Vorgänge: Hinweis im Eingang, Probelauf nach Art, schließen nach Bestätigung @desktop', async ({ page, instanz }) => {
  const { mandant } = await konto(page, { mandant: 'Bereinigen Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  ok(await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h))
  const b = await einliefern(page.request, mandant!, [pdf()], 'application/pdf')
  const gebucht = await api(page.request, 'commands', 'buchung.record', {
    beleg_id: b.beleg_id, paid: 'noch_offen', belegdaten: {
      belegart: 'rechnung', issuer: 'Papier Muster KG', belegdatum: '2026-04-01', leistungsdatum: '2026-04-01', rechnung_erhalten_am: '2026-04-01',
      rechnungsnummer: 'BQ-1', rows: [{ category: 'buerobedarf', netto: '100.00', steuersatz: '19' }],
    },
  }, h)
  ok(gebucht)
  // Asked before the booking and left open, as by a booking that did not settle its questions.
  const admin = new URL(process.env.DECUMA_DEV_POSTGRES_URL!)
  admin.pathname = '/' + instanz.db
  const frage = (art: string) =>
    `insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
     select v.mandant_id, gen_random_uuid(), v.id, '${art}', '[]', 'offen', v.gebucht_am - interval '1 minute', '{}'
       from vorgang v join beleg y on y.vorgang_id = v.id where y.id = '${b.beleg_id}';`
  const psql = (q: string) => {
    const r = spawnSync('psql', [admin.toString(), '-v', 'ON_ERROR_STOP=1', '-qc', q], { encoding: 'utf8' })
    expect(r.status, r.stderr).toBe(0)
  }
  psql(frage('kategorie_waehlen') + frage('empfaenger_weicht_ab'))
  const offen = 'Empfänger weicht ab: 1 bleibt offen. Ob die Leistung für euch war, entscheidet Aufwand und Vorsteuer; das beantwortest du am Vorgang'

  await page.goto('/#/eingang')
  const hinweis = page.getByTestId('bereinigen-hinweis')
  await expect(hinweis).toHaveText('1 Rückfrage hängt an Vorgängen, die schon gebucht sind. Rückfragen bereinigen')
  await hinweis.getByRole('link', { name: 'Rückfragen bereinigen' }).click()
  const sheet = page.getByRole('dialog', { name: 'Rückfragen gebuchter Vorgänge' })
  await expect(sheet.getByTestId('bereinigen-arten').getByRole('listitem')).toHaveText(['Kategorie wählen: 1 wird geschlossen', offen])
  await a11y(page)

  // Changed after the count: the confirm closes nothing, says so, and the count shows the new state.
  psql(frage('kategorie_waehlen'))
  await sheet.getByRole('button', { name: '1 Rückfrage schließen' }).click()
  let bestaetigen = page.getByRole('dialog', { name: '1 Rückfrage schließen?' })
  await expect(bestaetigen).toContainText('Die Rückfragen werden zurückgezogen; ihre Vorgänge bleiben gebucht.')
  await bestaetigen.getByRole('button', { name: '1 Rückfrage schließen' }).click()
  // The dialog stays with the refusal; its question follows the new count.
  bestaetigen = page.getByRole('dialog', { name: '2 Rückfragen schließen?' })
  await expect(bestaetigen.getByRole('alert')).toContainText('Seit der Prüfung hat sich etwas geändert; es wurde nichts geschlossen.')
  await bestaetigen.getByRole('button', { name: 'Abbrechen' }).click()
  await expect(sheet.getByTestId('bereinigen-arten').getByRole('listitem')).toHaveText(['Kategorie wählen: 2 werden geschlossen', offen])

  await sheet.getByRole('button', { name: '2 Rückfragen schließen' }).click()
  bestaetigen = page.getByRole('dialog', { name: '2 Rückfragen schließen?' })
  await bestaetigen.getByRole('button', { name: '2 Rückfragen schließen' }).click()
  await expect(sheet.getByRole('status')).toHaveText('2 Rückfragen geschlossen.')
  await expect(sheet.getByTestId('bereinigen-arten').getByRole('listitem')).toHaveText([offen])
  await expect(sheet.getByRole('button', { name: /schließen/ })).toHaveCount(0)
  await sheet.getByRole('link', { name: 'Fertig' }).click()
  await expect(page.getByTestId('bereinigen-hinweis')).toHaveCount(0)
})
