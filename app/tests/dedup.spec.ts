// The one-off repair of Bankumsätze read twice (ADR 0060) in the browser: on the Bankkonto the
// Inhaber sees the dry run, confirms, and a second dry run finds nothing (the repair is idempotent).
// A fetch between the dry run and the confirm changes the list: refused, the list is read again (D1).
// No Command stores a line twice any more, so the state of the old import is arranged in the
// database: the fetched lines are moved back onto the days of the file's lines, as in bank.rs
// (`mark_duplicates_marks_untouched_lines_read_twice`). Synthetic data only.
import { spawnSync } from 'node:child_process'
import { test as basis, expect, a11y, api, konto } from './hilfe'
import { starte } from './instanz'

const test = basis.extend<object, { instanz: { url: string; db: string } }>({
  instanz: [
    async ({}, use) => {
      const i = await starte(['--clock', '2026-01-26T09:00:00Z'])
      await use(i)
      await i.stop()
    },
    { scope: 'worker' },
  ],
  baseURL: async ({ instanz }, use) => use(instanz.url),
})

const b64 = (s: string) => Buffer.from(s).toString('base64')

test('Doppelte Umsätze: Probelauf, markieren nach Bestätigung, ein zweiter Probelauf findet nichts @desktop', async ({ page, instanz }) => {
  const { mandant } = await konto(page, { mandant: 'Doppelt Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  const ok = (r: { status: number; body: unknown }) => expect(r.status, JSON.stringify(r.body)).toBe(200)
  const k = await api(page.request, 'commands', 'bank_account.create', { name: 'Geschäftskonto', iban: `DE00${'3'.padStart(18, '0')}`, anfangssaldo: '10000.00', eroeffnet_am: '2026-01-01' }, h)
  ok(k)
  const konto_id: string = k.body.bank_account_id
  const profil = await api(page.request, 'commands', 'bank_profile.create', {
    name: 'Muster CSV',
    profile: {
      trennzeichen: ';', encoding: 'utf-8', kopfzeilen: 1, datumsformat: 'TT.MM.JJJJ', dezimaltrenner: ',', tausendertrenner: '.',
      columns: { posting_date: 1, value_date: 2, remittance_info: 3, name: 4, amount: 5 },
      vorzeichen: { kind: 'im_betrag' },
      ueberschriften: ['Buchungstag', 'Valuta', 'Verwendungszweck', 'Gegenpartei', 'Betrag'],
    },
  }, h)
  ok(profil)
  const csv = 'Buchungstag;Valuta;Verwendungszweck;Gegenpartei;Betrag\n20.01.2026;20.01.2026;Miete Januar;Muster Vermietung Gmb;-850,00\n21.01.2026;21.01.2026;Kontofuehrung;;-9,90\n22.01.2026;22.01.2026;Porto;Muster Post AG;-12,00\n23.01.2026;23.01.2026;Strom Januar;Muster Energie;-60,00\n'
  ok(await api(page.request, 'commands', 'bank_file.import', { bank_account_id: konto_id, content: b64(csv), profile_id: profil.body.profile_id }, h))
  // The fetch a week later, 8 days off, so the import of today pairs none of it.
  expect((await page.request.put('/dev/clock', { data: { time: '2026-02-02T10:00:00Z' } })).status()).toBe(200)
  const z = (tag: string, amount: string, text: string, name: string | null, r: string) => ({ posting_date: tag, amount, name, remittance_info: text, bank_reference: r })
  const abruf = async (...umsaetze: ReturnType<typeof z>[]) => {
    const f = await api(page.request, 'commands', 'bank_transaction.deliver', { bank_account_id: konto_id, source: 'fetch', umsaetze }, h)
    ok(f)
    expect(f.body.rows_new).toBe(umsaetze.length)
    const admin = new URL(process.env.DECUMA_DEV_POSTGRES_URL!)
    admin.pathname = '/' + instanz.db
    const refs = umsaetze.map((u) => `'${u.bank_reference}'`).join(',')
    const sql = spawnSync('psql', [admin.toString(), '-v', 'ON_ERROR_STOP=1', '-qc',
      `alter table bankumsatz disable trigger insert_only;
       update bankumsatz set buchungstag = buchungstag - 8 where bankkonto_id = '${konto_id}' and bankreferenz in (${refs});
       alter table bankumsatz enable trigger insert_only;`], { encoding: 'utf8' })
    expect(sql.status, sql.stderr).toBe(0)
  }
  await abruf(
    z('2026-01-28', '-850.00', 'SVWZ+Miete Januar EREF+M1', 'Muster Vermietung GmbH', 'E1'),
    z('2026-01-29', '-9.90', 'Entgelt Kontofuehrung', null, 'E2'),
    z('2026-01-31', '-60.00', 'Abschlag 0815', 'Muster Energie AG', 'E3'),
  )

  await page.goto('/#/konto/unternehmen/bank')
  await page.getByRole('link', { name: 'Doppelte Umsätze prüfen Geschäftskonto' }).click()
  const sheet = page.getByRole('dialog', { name: 'Doppelte Umsätze' })
  await expect(sheet.getByTestId('dedup-summe')).toHaveText(/2 Umsätze sind doppelt: schon aus der Datei vom 26\.01\.2026 eingelesen\.\s*1 bleibt unklar und kommt in die Rückfrage\./)
  await expect(sheet.getByTestId('dedup-zeile')).toHaveCount(3)
  await expect(sheet.getByTestId('dedup-zeile').first()).toContainText('20.01.2026 · Muster Vermietung GmbH')
  await expect(sheet.getByTestId('dedup-zeile').first()).toContainText('wie die Zeile vom 20.01.2026 aus der Datei vom 26.01.2026')
  await expect(sheet.locator('[data-action="hold"]')).toContainText('unklar: kommt in die Rückfrage')
  await a11y(page)

  // The porto payment is fetched while the list is open: the confirm marks nothing, the list is new.
  await abruf(z('2026-01-30', '-12.00', 'Porto', 'Muster Post AG', 'E4'))
  await sheet.getByRole('button', { name: '2 doppelte Umsätze markieren' }).click()
  const frage = page.getByRole('dialog', { name: '2 doppelte Umsätze markieren?' })
  await expect(frage).toContainText('Die Umsätze bleiben gespeichert und werden als doppelt markiert. Das lässt sich rückgängig machen.')
  await frage.getByRole('button', { name: '2 doppelte Umsätze markieren' }).click()
  await expect(sheet.getByRole('alert')).toContainText('Seit der Prüfung hat sich etwas geändert. Bitte neu prüfen.')
  await expect(sheet.getByTestId('dedup-zeile')).toHaveCount(4)

  await sheet.getByRole('button', { name: '3 doppelte Umsätze markieren' }).click()
  await page.getByRole('dialog', { name: '3 doppelte Umsätze markieren?' }).getByRole('button', { name: '3 doppelte Umsätze markieren' }).click()
  await expect(sheet.getByRole('status')).toHaveText('3 Umsätze als doppelt markiert, 1 in der Rückfrage.')
  await expect(sheet.getByRole('alert')).toHaveCount(0)
  // The second dry run, after the reload of the list: nothing left to mark.
  await expect(sheet.getByTestId('dedup-summe')).toHaveText('Keine doppelten Umsätze gefunden.')
  await expect(sheet.getByRole('button', { name: /markieren/ })).toHaveCount(0)
  const zweiter = await api(page.request, 'queries', 'bank_transaction.list_duplicates', { bank_account_id: konto_id }, h)
  expect([zweiter.body.marked, zweiter.body.held]).toEqual([0, 0])
})
