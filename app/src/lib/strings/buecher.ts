// Texts of the buecher area (prototype alignment). Same shape as strings.ts.
export const BUECHER = {
  'vorgang.neu.schritt': { de: 'Trag Betrag, Steuersatz und Kategorie ein, dann kannst du buchen. Mit „Erfassen“ siehst du alle Felder.', en: 'Enter the amount, tax rate and Kategorie, then you can book. "Capture" shows every field.' },
  'vorgang.weitere': { de: 'Weitere Angaben', en: 'More details' },
  'zahlungen.offene': { de: '{n} Bankumsätze sind noch nicht abgeglichen. Sag, wofür das Geld war.', en: '{n} Bankumsätze are not matched yet. Say what the money was for.' },
  'zahlungen.offene.eins': { de: '1 Bankumsatz ist noch nicht abgeglichen. Sag, wofür das Geld war.', en: '1 Bankumsatz is not matched yet. Say what the money was for.' },
  'zahlungen.abgleichen': { de: 'Abgleichen', en: 'Match' },
} satisfies Record<string, { de: string; en: string; quelle?: string }>
