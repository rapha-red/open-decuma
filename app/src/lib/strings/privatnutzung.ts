// Texts of the home-office days for both sides of the Tagespauschale (#231) and the monthly Buchung
// of the private use of a car (#230), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const PRIVATNUTZUNG = {
  'ho.titel': { de: 'Homeoffice-Tage mit Anstellung und Betrieb', en: 'Home-office days with employment and business' },
  'ho.text': { de: 'Die Tagespauschale gibt es je Tag nur einmal. Gib deine Tage einmal für beide Seiten an: Anlage N und Einnahmenüberschussrechnung lesen dieselbe Angabe.', en: 'The Tagespauschale exists once per day. State your days once for both sides: the Anlage N and the Einnahmenüberschussrechnung read the same statement.' },
  'ho.nur_anstellung': { de: 'Tage nur für die Anstellung', en: 'Days for the employment only' },
  'ho.nur_betrieb': { de: 'Tage nur für den Betrieb', en: 'Days for the business only' },
  'ho.beide': { de: 'Tage mit beiden Tätigkeiten', en: 'Days with both activities' },
  'ho.davon_betrieb': { de: 'davon dem Betrieb zugeordnet', en: 'of these assigned to the business' },
  'ho.davon_anstellung': { de: 'davon der Anstellung zugeordnet', en: 'of these assigned to the employment' },
  'ho.kuerzen': { de: 'Über dem Höchstbetrag kürzen bei', en: 'Above the cap, cut on' },
  'ho.kuerzen.keine': { de: 'noch nicht entschieden', en: 'not decided yet' },
  'ho.kuerzen.employment': { de: 'der Anstellung', en: 'the employment' },
  'ho.kuerzen.business': { de: 'dem Betrieb', en: 'the business' },
  'ho.ergebnis': { de: 'Anlage N: {n} Tage ({nb}); Einnahmenüberschussrechnung: {e} Tage ({eb})', en: 'Anlage N: {n} days ({nb}); Einnahmenüberschussrechnung: {e} days ({eb})' },
  'ho.grund': { de: 'Meine Homeoffice-Tage', en: 'My home-office days' },
  'kfz.titel': { de: 'Private Nutzung des Fahrzeugs', en: 'Private use of the car' },
  'kfz.text': { de: 'Decuma bucht die private Nutzung nach der 1-Prozent-Regel je Monat: 80 Prozent mit Umsatzsteuer, 20 Prozent ohne, gegen dein Privatkonto. Ein schon gebuchter Monat wird nicht doppelt gebucht.', en: 'Decuma books the private use under the 1 percent rule per month: 80 percent with Umsatzsteuer, 20 percent without, against your Privatkonto. A month already booked is not booked twice.' },
  'kfz.buchen': { de: 'Abgelaufene Monate buchen', en: 'Book the months that have ended' },
  'kfz.gebucht': { de: '{n} Monate gebucht, {s} storniert und neu gebucht, {u} unverändert.', en: '{n} months booked, {s} cancelled and booked anew, {u} unchanged.' },
} as const satisfies Record<string, Entry>
