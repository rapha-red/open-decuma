// Texts of own Anzahlungen to a supplier in the capture form (kb anzahlung-und-schlussrechnung-
// sonderfaelle.md, Abschnitt 5), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const ANZAHLUNG = {
  'erfassen.anzahlung': { de: 'Anzahlungsrechnung: die Leistung folgt erst', en: 'Prepayment invoice: the service follows later' },
  'erfassen.anzahlung.l': { de: 'Der Betrag steht bis zur Leistung auf einem Anzahlungskonto, nicht als Ausgabe. Die Vorsteuer zählt, sobald Rechnung und Zahlung da sind.', en: 'Until the service the amount stands on a prepayment account, not as an expense. The Vorsteuer counts once invoice and payment are there.' },
  'erfassen.anzahlung.was': { de: 'Was ist bestellt?', en: 'What is ordered?' },
  'erfassen.anzahlung.service': { de: 'Eine Dienstleistung (Beratung, Wartung, Veranstaltung)', en: 'A service (consulting, maintenance, event)' },
  'erfassen.anzahlung.goods': { de: 'Waren oder Material', en: 'Goods or material' },
  'erfassen.anzahlung.intangible_asset': { de: 'Software oder ein Recht für das Anlagevermögen', en: 'Software or a right for the fixed assets' },
  'erfassen.anzahlung.equipment': { de: 'Büro- oder Geschäftsausstattung', en: 'Office or business equipment' },
  'erfassen.anzahlung.machinery': { de: 'Maschine oder technische Anlage', en: 'Machine or technical plant' },
  'erfassen.anzahlung.building': { de: 'Gebäude auf eigenem Grundstück', en: 'Building on own land' },
  'erfassen.anzahlung.land': { de: 'Grundstück', en: 'Land' },
  'abgleich.anzahlung': { de: 'Anzahlung, Rechnung folgt', en: 'Prepayment, invoice follows' },
  'erfassen.abgesetzt': { de: 'Abgezogene Anzahlung laut Rechnung, brutto (optional)', en: 'Prepayment deducted on the invoice, gross (optional)' },
} satisfies Record<string, Entry>
