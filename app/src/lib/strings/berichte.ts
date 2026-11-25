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
} satisfies Record<string, { de: string; en: string; quelle?: string }>
