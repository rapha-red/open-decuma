// Texts of the capture round (reading again, the proposed Kategorie). Same shape as strings.ts.
export const ERFASSUNG = {
  'lesen.erneut': { de: 'Erneut lesen', en: 'Read again' },
  'lesen.antwort': { de: 'Deine Antwort', en: 'Your answer' },
  'lesen.antworten': { de: 'Antworten', en: 'Answer' },
  'lesen.hinweise': { de: 'Hinweise zum Beleg', en: 'Notes on the Beleg' },
  'lesen.fehlgeschlagen': { de: 'Der Beleg konnte gerade nicht gelesen werden. Lies ihn erneut oder erfasse seine Daten.', en: 'The Beleg could not be read just now. Read it again or enter its data.' },
  'lesen.ungelesen': { de: 'Der Beleg ist noch nicht gelesen. Lies ihn erneut oder erfasse seine Daten.', en: 'The Beleg is not read yet. Read it again or enter its data.' },
  'lesen.erneut.ok': { de: 'Beleg gelesen.', en: 'Beleg read.' },
  'lesen.erneut.nichts': { de: 'Der Beleg konnte wieder nicht gelesen werden.', en: 'The Beleg could not be read again.' },
  'leistung.vorschlag': { de: 'Belegdatum als Tag der Leistung übernehmen', en: 'Use the invoice date as the day of the supply' },
  'leistung.vorschlag.tip': { de: 'Nur wenn die Leistung an diesem Tag erbracht wurde. Sonst trag den Tag der Leistung ein.', en: 'Only if the supply was made on that day. Otherwise enter the day of the supply.' },
  'vorab.zahlung': { de: 'Zeitraum der Zahlung', en: 'Period of the payment' },
  'vorab.leistung': { de: 'Zeitraum der Leistung', en: 'Period of the supply' },
  'besitz.leistung': { de: 'Tag der Leistung', en: 'Day of the supply' },
  'besitz.eingang': { de: 'Rechnungseingang', en: 'Receipt' },
  'besitz.karte': { de: 'Kartenzahlung', en: 'Card payment' },
} satisfies Record<string, { de: string; en: string; quelle?: string }>
