// Texts of the questions with choices on the case screen (fix35), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const FRAGEN = {
  'wahl.antworten': { de: 'Antworten', en: 'Answer' },
  'wahl.waehlen': { de: 'Bitte wählen', en: 'Please choose' },
  'wahl.zeile': { de: 'Zeile {n}', en: 'Line {n}' },
  'wahl.feld.leistungsdatum': { de: 'Tag der Leistung', en: 'Day of the supply' },
  'wahl.feld.corrects_invoice_number': { de: 'Nummer der Rechnung', en: 'Number of the invoice' },
  'wahl.feld.buchung_id': { de: 'Buchung', en: 'Buchung' },
  'wahl.feld.corrected_beleg_id': { de: 'Berichtigte Rechnung', en: 'Corrected invoice' },
  'wahl.feld.amendment_received_on': { de: 'Zugang der Berichtigung', en: 'Day the correction arrived' },
  'wahl.feld.reason': { de: 'Grund', en: 'Reason' },
} satisfies Record<string, Entry>
