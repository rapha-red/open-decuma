// Texts of the repair of questions left open on booked cases (Eingang), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const BEREINIGEN = {
  'bereinigen.hinweis': { de: '{n} {n?Rückfrage hängt|Rückfragen hängen} an Vorgängen, die schon gebucht sind.', en: '{n} {n?question belongs|questions belong} to cases that are booked already.' },
  'bereinigen.oeffnen': { de: 'Rückfragen bereinigen', en: 'Clean up questions' },
  'bereinigen.titel': { de: 'Rückfragen gebuchter Vorgänge', en: 'Questions of booked cases' },
  'bereinigen.sub': { de: 'Was die Buchung schon beantwortet hat, wird geschlossen; wie beim Buchen heute.', en: 'What the booking answered already is closed, as booking does now.' },
  'bereinigen.zu': { de: '{art}: {n} {n?wird|werden} geschlossen', en: '{art}: {n} closed' },
  'bereinigen.offen': { de: '{art}: {n} {n?bleibt|bleiben} offen', en: '{art}: {n} {n?stays|stay} open' },
  'bereinigen.vorsteuer': { de: 'Empfänger weicht ab mit Vorsteuer: {n} {n?bleibt|bleiben} offen, {n?sie steht|sie stehen} in der Prüfung vor der Voranmeldung', en: 'Recipient differs, with Vorsteuer: {n} {n?stays|stay} open for the check before the Voranmeldung' },
  'bereinigen.keine': { de: 'Keine Rückfrage zu bereinigen.', en: 'No question to clean up.' },
  'bereinigen.schliessen': { de: '{n} {n?Rückfrage|Rückfragen} schließen', en: 'Close {n} {n?question|questions}' },
  'bereinigen.frage': { de: '{n} {n?Rückfrage|Rückfragen} schließen?', en: 'Close {n} {n?question|questions}?' },
  'bereinigen.folge': { de: 'Die Rückfragen werden zurückgezogen; ihre Vorgänge bleiben gebucht. Das Protokoll hält jede einzeln fest.', en: 'The questions are withdrawn; their cases stay booked. The log records each one.' },
  'bereinigen.fertig': { de: '{n} {n?Rückfrage|Rückfragen} geschlossen.', en: '{n} {n?question|questions} closed.' },
  'bereinigen.art.kategorie_waehlen': { de: 'Kategorie wählen', en: 'Choose the Kategorie' },
  'bereinigen.art.reading_question': { de: 'Frage zum Beleg (etwa Tag der Leistung)', en: 'Question on the Beleg (such as the day of the supply)' },
  'bereinigen.art.empfaenger_weicht_ab': { de: 'Empfänger weicht ab', en: 'Recipient differs' },
  'bereinigen.art.andere': { de: 'Andere Rückfragen', en: 'Other questions' },
} satisfies Record<string, Entry>
