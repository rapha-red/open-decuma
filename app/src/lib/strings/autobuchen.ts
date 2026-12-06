// Texts of "Automatisch buchen ab Konfidenz" (ADR 0062), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const AUTOBUCHEN = {
  'auto.titel': { de: 'Automatisch buchen ab Konfidenz', en: 'Book automatically from a confidence' },
  'auto.text': { de: 'Ein gelesener Beleg wird so gebucht, wie Decuma ihn vorschlägt, wenn jede Kategorie mindestens die Schwelle ihrer Fragenart erreicht, der Betrag die Grenze nicht übersteigt und nichts den Vorgang anhält. Im Verlauf steht, worauf die Buchung beruht; eine Stornobuchung macht sie rückgängig.', en: 'A read Beleg is booked as Decuma proposes it when every Kategorie reaches at least the threshold of its question kind, the amount does not exceed the limit and nothing holds the case. The history shows what the booking rests on; a Storno reverses it.' },
  'auto.an': { de: 'Automatisch buchen', en: 'Book automatically' },
  'auto.kind.category': { de: 'Kategorie einer Belegzeile', en: 'Kategorie of a line of a Beleg' },
  'auto.schwelle': { de: 'Schwelle in %', en: 'Threshold in %' },
  'auto.standard': { de: 'Schwelle für alle Fragenarten ohne eigene, in %', en: 'Threshold for every question kind without its own, in %' },
  'auto.kalibriert': { de: 'leer: kalibrierte Schwelle', en: 'empty: calibrated threshold' },
  'auto.gemessen': { de: 'Gemessen bei {s} %: Präzision {p} %, untere Grenze {w} % (Wilson), {n} Fälle, Stand {v}', en: 'Measured at {s} %: precision {p} %, lower bound {w} % (Wilson), {n} cases, version {v}' },
  'auto.unter': { de: 'Das liegt unter der Mindestpräzision (untere Grenze 99 %): ohne eigene Schwelle bucht diese Fragenart nicht allein.', en: 'That is below the minimum precision (lower bound 99 %): without a threshold of your own this question kind does not book alone.' },
  'auto.ohne': { de: 'Keine Kalibrierung: ohne eigene Schwelle bucht diese Fragenart nicht allein.', en: 'No calibration: without a threshold of your own this question kind does not book alone.' },
  'auto.grenze': { de: 'Höchstens bis Bruttobetrag je Beleg (€, leer: ohne Grenze)', en: 'At most up to the gross amount per Beleg (EUR, empty: no limit)' },
  'auto.speichern': { de: 'Speichern', en: 'Save' },
  'auto.gespeichert': { de: 'Gespeichert.', en: 'Saved.' },
  'auto.geaendert': { de: 'Zuletzt geändert am {tag}.', en: 'Last changed on {tag}.' },
  'auto.nur_inhaber': { de: 'Nur der Inhaber ändert das, mit seinem zweiten Faktor.', en: 'Only the Inhaber changes this, with his second factor.' },
} satisfies Record<string, Entry>
