// Texts of the berichte area (prototype alignment). Same shape as strings.ts.
export const BERICHTE = {
  'tab.anlagen': { de: 'Anlagen', en: 'Anlagen' },
  'au.laedt': { de: 'Wird geladen …', en: 'Loading …' },
  'au.leer': { de: 'Vom {von} bis {bis} gibt es keine Buchungen. Wähle oben einen anderen Zeitraum.', en: 'There are no Buchungen from {von} to {bis}. Choose another period above.' },
  'au.leer.wj': { de: 'Laufendes Wirtschaftsjahr zeigen', en: 'Show the current Wirtschaftsjahr' },
  'au.datev': { de: 'DATEV-Export', en: 'DATEV export' },
  'au.bwa.leere': { de: 'Leere Zeilen zeigen', en: 'Show empty lines' },
  'au.bwa.leere.zu': { de: 'Leere Zeilen ausblenden', en: 'Hide empty lines' },
  'op.filter': { de: 'Alter filtern', en: 'Filter by age' },
  'ch.leer.zeitraum': { de: 'Im gewählten Zeitraum gibt es keine Buchungen. Die Diagramme zeigen die letzten zwölf Monate.', en: 'There are no Buchungen in the chosen period. The charts show the last twelve months.' },
  'au.ab': { de: 'Mit Abschlussbuchungen', en: 'With closing entries' },
  'au.ab.tip': { de: 'Ausgeschaltet zeigen die Auswertungen die Bücher ohne die gebuchten Abschlussbuchungen des Jahresabschlusses (Abschreibungen, Abgrenzungen, Rückstellungen, Steuern): so, wie sie vor dem Abschluss stehen.', en: 'Switched off, the reports show the books without the posted closing entries of the Jahresabschluss (depreciation, accruals, provisions, taxes): as they stand before the closing.' },
} satisfies Record<string, { de: string; en: string; quelle?: string }>
