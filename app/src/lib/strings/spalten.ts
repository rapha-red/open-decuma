// Texts of the column recognition of a CSV bank file (D-426 (11)), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const SPALTEN = {
  'spalten.erkannt': { de: 'Spalten erkannt.', en: 'Columns recognised.' },
  'spalten.erkannt.wie': { de: 'Spalten erkannt, wie bei {profil}.', en: 'Columns recognised, as for {profil}.' },
  'spalten.frage': { de: 'Nicht sicher: Welche Spalte ist {feld}?', en: 'Not certain: which column is {feld}?' },
  'spalten.frage.datum': { de: 'Nicht sicher: Wie ist das Datum {wert} zu lesen?', en: 'Not certain: how is the date {wert} to be read?' },
  'spalten.alle': { de: 'Alle Spalten ansehen', en: 'View all columns' },
  'spalten.nr': { de: 'Spalte {n}', en: 'Column {n}' },
  'spalten.keine': { de: 'keine', en: 'none' },
  'spalten.merkt': { de: 'Die Zuordnung wird gespeichert. Die nächste Datei dieser Bank wird ohne Frage gelesen.', en: 'The mapping is saved. The next file of this bank is read without a question.' },
  'profil.lead': { de: 'Gespeicherte Zuordnungen für CSV-Dateien. Eine Datei mit denselben Spaltenbezeichnungen wird ohne Frage gelesen.', en: 'Saved mappings for CSV files. A file with the same column names is read without a question.' },
  'profil.entfernen': { de: 'Entfernen', en: 'Remove' },
  'profil.entfernt': { de: 'Zuordnung entfernt. Die nächste Datei dieser Bank wird neu erkannt.', en: 'Mapping removed. The next file of this bank is recognised afresh.' },
} satisfies Record<string, Entry>
