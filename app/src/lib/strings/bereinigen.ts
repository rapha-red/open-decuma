// Texts of the repair of questions left open on booked cases (Eingang), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const BEREINIGEN = {
  'bereinigen.hinweis': { de: '{n} {n?Rückfrage hängt|Rückfragen hängen} an Vorgängen, die schon gebucht sind.', en: '{n} {n?question belongs|questions belong} to cases that are booked already.' },
  'bereinigen.oeffnen': { de: 'Rückfragen bereinigen', en: 'Clean up questions' },
  'bereinigen.titel': { de: 'Rückfragen gebuchter Vorgänge', en: 'Questions of booked cases' },
  'bereinigen.sub': { de: 'Was die Buchung schon beantwortet hat, wird geschlossen; wie beim Buchen heute.', en: 'What the booking answered already is closed, as booking does now.' },
  'bereinigen.zu': { de: '{art}: {n} {n?wird|werden} geschlossen', en: '{art}: {n} closed' },
  'bereinigen.offen': { de: '{art}: {n} {n?bleibt|bleiben} offen', en: '{art}: {n} {n?stays|stay} open' },
  'bereinigen.empfaenger': { de: 'Empfänger weicht ab: {n} {n?bleibt|bleiben} offen. Ob die Leistung für euch war, entscheidet Aufwand und Vorsteuer; das beantwortest du am Vorgang', en: 'Recipient differs: {n} {n?stays|stay} open. Whether the supply was for the business decides the expense and the Vorsteuer; answer it in the case' },
  'bereinigen.keine': { de: 'Keine Rückfrage zu bereinigen.', en: 'No question to clean up.' },
  'bereinigen.schliessen': { de: '{n} {n?Rückfrage|Rückfragen} schließen', en: 'Close {n} {n?question|questions}' },
  'bereinigen.frage': { de: '{n} {n?Rückfrage|Rückfragen} schließen?', en: 'Close {n} {n?question|questions}?' },
  'bereinigen.folge': { de: 'Die Rückfragen werden zurückgezogen; ihre Vorgänge bleiben gebucht. Das Protokoll hält jede einzeln fest.', en: 'The questions are withdrawn; their cases stay booked. The log records each one.' },
  'bereinigen.fertig': { de: '{n} {n?Rückfrage|Rückfragen} geschlossen.', en: '{n} {n?question|questions} closed.' },
  'bereinigen.art.kategorie_waehlen': { de: 'Kategorie wählen', en: 'Choose the Kategorie' },
  'bereinigen.art.reading_question': { de: 'Frage zum Beleg', en: 'Question on the Beleg' },
  'bereinigen.lesen.missing_supply_date': { de: 'Tag der Leistung fehlt', en: 'Day of the supply missing' },
  'bereinigen.lesen.supply_date': { de: 'Tag der Leistung', en: 'Day of the supply' },
  'bereinigen.lesen.tax_amount': { de: 'Steuerbetrag', en: 'Tax amount' },
  'bereinigen.lesen.issue_date': { de: 'Rechnungsdatum', en: 'Invoice date' },
  'bereinigen.lesen.document_kind': { de: 'Belegart', en: 'Kind of Beleg' },
  'bereinigen.lesen.category': { de: 'Kategorie beim Lesen', en: 'Kategorie when reading' },
  'bereinigen.art.empfaenger_weicht_ab': { de: 'Empfänger weicht ab', en: 'Recipient differs' },
  'bereinigen.art.andere': { de: 'Andere Rückfragen', en: 'Other questions' },
} satisfies Record<string, Entry>
