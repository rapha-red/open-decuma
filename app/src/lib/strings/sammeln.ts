// Several at once in the Eingang (ADR 0056), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const SAMMELN = {
  'sammel.alle': { de: 'Alle {n} Vorschläge dieser Seite auswählen', en: 'Select all {n} Vorschläge on this page' },
  'sammel.zeigen': { de: 'Nur die {n} Vorschläge zeigen', en: 'Show only the {n} Vorschläge' },
  'sammel.anderswo': { de: '(davon {n} auf anderen Seiten)', en: '({n} of them on other pages)' },
  'sammel.was': { de: '{n} werden gebucht wie vorgeschlagen, zusammen {summe}.', en: '{n} are booked as proposed, {summe} in total.' },
  'sammel.ohne': { de: '(ohne {n} ohne Betrag in Euro)', en: '(without {n} that have no amount in euro)' },
  'sammel.laeuft': { de: 'Wird gebucht …', en: 'Booking …' },
  'sammel.ergebnis': { de: 'Ergebnis', en: 'Result' },
  'sammel.n_von_m': { de: '{n} von {m} erledigt.', en: '{n} of {m} done.' },
  'sammel.fragen': { de: '{n} mit neuer Rückfrage.', en: '{n} with a new Rückfrage.' },
  'sammel.einzeln': { de: 'Jeder Eintrag steht einzeln im Verlauf und lässt sich einzeln stornieren.', en: 'Each entry stands on its own in the Verlauf and can be reversed on its own.' },
  'sammel.hinweis': { de: 'Bei {n}: {text}', en: 'For {n}: {text}' },
  'sammel.nicht': { de: 'Nicht erledigt: {n}', en: 'Not done: {n}' },
  'sammel.geaendert': { de: 'Der Vorschlag hat sich inzwischen geändert.', en: 'The proposal has changed in the meantime.' },
  'sammel.offen': { de: 'Ohne Antwort: {n}. Vielleicht sind sie schon erledigt; noch einmal senden führt nichts doppelt aus.', en: 'No answer for {n}. They may be done already; sending again runs nothing twice.' },
  'sammel.nochmal': { de: 'Noch einmal senden', en: 'Send again' },
  'sammel.zu': { de: 'Fertig', en: 'Done' },
  'gruppe.titel': { de: 'Eine Antwort für mehrere Fragen', en: 'One answer for several questions' },
  'gruppe.lead': { de: 'Gleiche Frage, gleicher Aussteller, gleiche Angaben. Gebucht wird dabei nichts, es entstehen Vorschläge. Jede Antwort steht einzeln im Verlauf.', en: 'Same question, same issuer, same facts. Nothing is booked by it, proposals result. Each answer stands on its own in the Verlauf.' },
  'gruppe.n': { de: '{n} Belege · {summe}', en: '{n} Belege · {summe}' },
  'gruppe.zeigen': { de: 'Belege ansehen', en: 'See the Belege' },
  'gruppe.antworten': { de: '{n} Fragen beantworten', en: 'Answer {n} questions' },
} satisfies Record<string, Entry>
