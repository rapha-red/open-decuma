// Umstieg von anderer Software (Migration 1): the seven steps of the prototype routes with the
// second synthetic seed (tests/fixtures/umstieg). "Weiter" on the balance step stays disabled until
// every difference is accepted, and one line says how many are open. UI_CHECK=<dir> keeps a
// screenshot of each step.
import { resolve } from 'node:path'
import { test, expect, a11y, konto, api, keinQuerscrollen } from './hilfe'

const FIXTURES = resolve(import.meta.dirname, '../../tests/fixtures/umstieg')

test('Umstieg im laufenden Jahr: hochladen, Rückfragen, Salden mit Grund, frühere Meldungen, anwenden', async ({ page }, info) => {
  const { mandant } = await konto(page, { mandant: 'Muster GmbH' })
  const h = { 'Decuma-Mandant': mandant! }
  await api(page.request, 'commands', 'master_data.set', { steuernummer: 'Muster-Steuernummer' }, h)
  await api(page.request, 'commands', 'master_data.set_from', { valid_from: '2026-01-01', besteuerungsart: 'soll', voranmeldungszeitraum: 'monat', kleinunternehmer: false }, h)
  const bild = async (name: string) => {
    if (process.env.UI_CHECK) await page.screenshot({ path: `${process.env.UI_CHECK}/${info.project.name}-${name}.png`, fullPage: true })
  }

  await page.goto('/#/konto/unternehmen/daten')
  await expect(page.getByRole('link', { name: 'Umstieg starten' })).toBeVisible()
  await bild('0-daten')
  await page.getByRole('link', { name: 'Umstieg starten' }).click()
  const sheet = page.getByRole('dialog', { name: 'Umstieg von anderer Software' })
  await expect(sheet.getByRole('heading', { name: 'Aus welchem Programm kommst du?' })).toBeVisible()
  await a11y(page)
  await bild('1-quelle')
  await sheet.getByRole('button', { name: 'Weiter' }).click()

  await sheet.getByLabel('Im laufenden Jahr').check()
  await sheet.getByLabel('Letzter Monat im alten Programm').selectOption({ label: 'März 2026' })
  await bild('2-zeitpunkt')
  await sheet.getByRole('button', { name: 'Weiter' }).click()

  await expect(page).toHaveURL(/umstieg\/hochladen/)
  await sheet.getByLabel('Dateien wählen').setInputFiles([`${FIXTURES}/EXTF_Buchungsstapel_2026Q1.csv`, `${FIXTURES}/susa-2026-03-31.csv`])
  await expect(sheet.getByText('Gelesen und geprüft. Noch ist nichts gebucht.')).toBeVisible()
  // Contacts and Belege come along (#204): a Kunden list and one Beleg named by its Belegnummer.
  await sheet.getByLabel('Kunden (CSV)').setInputFiles({ name: 'kunden.csv', mimeType: 'text/csv', buffer: Buffer.from('Name;Kundennummer;Kundenart\nMuster AG;10000;unternehmer\n') })
  await expect(sheet.getByText('1 neu, 0 schon vorhanden')).toBeVisible()
  await sheet.getByLabel('Belege wählen').setInputFiles({ name: 'AR2026-001.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4\n% Muster\n%%EOF\n') })
  await expect(sheet.getByText('1 zu ihren Buchungen, 0 in den Eingang mit Rückfrage')).toBeVisible()
  // A DATEV Debitoren/Kreditoren file (#216): the Kreditor becomes a Lieferant.
  const stamm = ['"EXTF";700;16;"Debitoren/Kreditoren";5;20260405100000000;;"";"";"";1001;1;20260101;4;;;"";"";;;;"";;"";;;"";;;"";""', Array.from({ length: 254 }, (_, i) => `Feld ${i + 1}`).join(';'), Array.from({ length: 254 }, (_, i) => ({ 1: '70000', 2: '"Muster OHG"', 112: '10', 113: '3,00', 116: '30' })[i + 1] ?? '').join(';')].join('\r\n') + '\r\n'
  await sheet.getByLabel('Debitoren/Kreditoren (DATEV)').setInputFiles({ name: 'EXTF_Stamm.csv', mimeType: 'text/csv', buffer: Buffer.from(stamm) })
  await expect(sheet.getByText('2 neu, 0 schon vorhanden')).toBeVisible()
  // Several payment terms of the Kreditor: a question of the contacts, the partner comes without it.
  await expect(sheet.getByTestId('kontakt-fragen')).toContainText('Zahlungsziel')
  // The same Beleg under another name is kept once, and the screen says so.
  await sheet.getByLabel('Belege wählen').setInputFiles({ name: 'kopie.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4\n% Muster\n%%EOF\n') })
  await expect(page.getByText(/denselben Inhalt wie AR2026-001.pdf/)).toBeVisible()
  await expect(sheet.getByRole('button', { name: 'Weiter' })).toBeDisabled()
  await a11y(page)
  await bild('3-hochladen')
  const frage = (text: string | RegExp) => sheet.getByRole('listitem').filter({ hasText: text })
  await frage('Konto 6390').getByLabel('Bezeichnung').fill('Sonstige Kosten (bisher)')
  await frage('Konto 6390').getByRole('button', { name: 'Übernehmen' }).click()
  await frage('zwei Sachkonten').getByLabel('Konto mit dem Nettobetrag').fill('6815')
  await frage('zwei Sachkonten').getByRole('button', { name: 'Übernehmen' }).click()
  await expect(sheet.getByRole('heading', { name: 'Rückfragen' })).toHaveCount(0)
  await sheet.getByRole('button', { name: 'Weiter' }).click()

  await expect(sheet.getByText('Offene Abweichungen ohne Grund: 2.')).toBeVisible()
  await expect(sheet.getByRole('button', { name: 'Weiter' })).toBeDisabled()
  await a11y(page)
  await keinQuerscrollen(page)
  await bild('4-salden')
  for (const k of ['6300', '6390']) {
    await sheet.getByLabel(`Grund für die Abweichung bei Konto ${k}`).fill('Das bisherige Programm führte die Kosten auf 6300')
    await sheet.getByRole('row').filter({ hasText: k }).getByRole('button', { name: 'Akzeptieren' }).click()
  }
  await expect(sheet.getByText('Jede Abweichung hat einen Grund.')).toBeVisible()
  await sheet.getByRole('button', { name: 'Weiter' }).click()

  const zeile = (monat: string) => sheet.getByRole('row').filter({ hasText: monat })
  await zeile('Januar 2026').getByRole('button', { name: 'extern abgegeben' }).click()
  await zeile('Januar 2026').getByLabel('Transferticket').fill('Muster-Ticket-1')
  await zeile('Januar 2026').getByLabel('Kennzahlen wie übermittelt').fill('81=10000; 66=190,00; 83=1710,00')
  await zeile('Januar 2026').getByRole('button', { name: 'Übernehmen' }).click()
  for (const m of ['Februar 2026', 'März 2026']) await zeile(m).getByRole('button', { name: 'nicht abgegeben' }).click()
  await expect(sheet.getByText('Jeder Zeitraum hat eine Antwort.')).toBeVisible()
  await a11y(page)
  await bild('5-meldungen')
  await sheet.getByRole('button', { name: 'Weiter' }).click()

  await expect(sheet.getByText('Alles ist geprüft.')).toBeVisible()
  await bild('6-anwenden')
  await sheet.getByRole('button', { name: 'Freigeben und anwenden' }).click()
  await page.getByRole('dialog', { name: 'Import jetzt anwenden?' }).getByRole('button', { name: 'Freigeben und anwenden' }).click()
  await expect(sheet.getByText('Importierte Buchungen: 8.')).toBeVisible()
  await a11y(page)
  await sheet.getByRole('button', { name: 'Weiter: was von Hand bleibt' }).click()

  await expect(sheet.getByRole('heading', { name: 'Was du von Hand überträgst' })).toBeVisible()
  await sheet.getByRole('listitem').filter({ hasText: 'Nächste Rechnungsnummer' }).getByRole('button', { name: 'Erledigt' }).click()
  await expect(sheet.getByRole('listitem').filter({ hasText: 'Nächste Rechnungsnummer' })).toContainText('erledigt')
  await a11y(page)
  await bild('7-nacharbeit')
})
