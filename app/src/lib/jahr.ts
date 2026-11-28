// The yearly returns as Meldungen (Year-end 2, #132): Umsatzsteuererklärung, Körperschaftsteuer-,
// Gewerbesteuererklärung, Einnahmenüberschussrechnung and E-Bilanz share one screen and one Freigabe.
// Each has its own Commands; this module reads them into one shape.
import { command, query } from './api'

export const ARTEN = ['ust', 'kst', 'gewst', 'euer', 'ebilanz', 'feststellung', 'eroeffnungsbilanz'] as const
export type Art = (typeof ARTEN)[number]
const NAMEN: Record<Art, string> = {
  ust: 'umsatzsteuererklaerung',
  kst: 'koerperschaftsteuererklaerung',
  gewst: 'gewerbesteuererklaerung',
  euer: 'euer',
  ebilanz: 'ebilanz',
  feststellung: 'feststellungserklaerung',
  eroeffnungsbilanz: 'opening_ebilanz',
}
/** `kst-2026` is the Körperschaftsteuererklärung of 2026. */
export function jahrMeldung(id: string): { art: Art; jahr: number } | null {
  const m = /^(ust|kst|gewst|euer|ebilanz|feststellung|eroeffnungsbilanz)-(\d{4})$/.exec(id)
  return m ? { art: m[1] as Art, jahr: Number(m[2]) } : null
}
/** The E-Bilanz of a year and of the Eröffnungsbilanz: no form in Mein ELSTER, handed in with a program. */
export const ohneFormular = (art: Art) => art === 'ebilanz' || art === 'eroeffnungsbilanz'

export type Zeile = { schluessel: string; nr: number | null; text: string; wert: string | null; herkunft: string; kennzahl?: string | null; formularzeile?: string | null }
export type Frage = { schluessel: string; frage: string; norm: string }
export type Marke = { schluessel: string; titel: string; norm: string; ausloeser: string[] }
export type Differenz = { period: string; feld: string; gemeldet: string; buecher: string; difference: string }
export type Sicht = {
  art: Art
  jahr: number
  meldung: string
  zustand: string
  berichtigung: boolean
  zeilen: Zeile[]
  rueckfragen: Frage[]
  markierungen: Marke[]
  /** Positive: to pay; negative: refund; null: the return carries no amount. */
  abschluss: string | null
  frist: string | null
  fristName: string
  naechster: string
  /** Umsatzsteuererklärung: the Kennzahlen of the form this version does not fill. */
  ausgelassen: string[]
  nichtUnterstuetzt: string | null
  stand_hash: string
  /** Umsatzsteuererklärung only: Voranmeldungen still open and those that differ from the books. */
  offen: string[]
  differenzen: Differenz[]
  zm: Differenz[]
  /** E-Bilanz only: the checks of the run. */
  kontrollen: { pruefung: string; ok: boolean }[]
  abgegeben: { version: number; weg: string; transferticket: string | null; transmitted_on: string | null }[]
  /** The warnings of the reading (for example buchfuehrungsgrenze_ueberschritten of the EÜR). */
  warnungen: Warnung[]
  /** Feststellungserklärung only: the Gesellschafter with their number. */
  gesellschafter: { nr: number; gesellschafter_id: string; name: string }[]
  /** EÜR only: the monthly Buchung of the car's private use, or the question that keeps it from booking. */
  kfzBuchung?: { months?: string[]; question?: string; key?: string } | null
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Roh = any
const lesenRoh = (art: Art, jahr: number) => query(`${NAMEN[art]}.get` as never, { year: jahr } as never) as Promise<Roh>

export async function sichtLesen(art: Art, jahr: number): Promise<Sicht> {
  const r = await lesenRoh(art, jahr)
  if (art === 'ust') {
    return {
      art,
      jahr,
      meldung: r.meldung,
      zustand: r.state,
      berichtigung: r.berichtigung,
      zeilen: r.rows.map((z: Roh) => ({ schluessel: z.feld, nr: z.zeile, text: z.name, wert: z.wert, herkunft: 'berechnet', kennzahl: z.kennzahl })),
      rueckfragen: [],
      markierungen: [],
      abschluss: r.abschluss,
      frist: r.frist,
      fristName: '',
      naechster: r.next_step,
      ausgelassen: r.nicht_unterstuetzt.map((n: string[]) => n[0]),
      nichtUnterstuetzt: null,
      stand_hash: r.stand_hash,
      offen: r.abstimmung.offen,
      differenzen: r.abstimmung.differenzen,
      zm: r.zusammenfassende_meldungen.filter((d: Differenz) => Number(d.difference) !== 0),
      kontrollen: [],
      abgegeben: r.transmitted,
      warnungen: r.warnings ?? [],
      gesellschafter: [],
    }
  }
  return {
    art,
    jahr,
    meldung: r.meldung,
    zustand: r.state,
    berichtigung: r.berichtigung,
    zeilen: r.rows.map((z: Roh) => ({ schluessel: z.schluessel, nr: z.nr, text: z.name, wert: z.wert, herkunft: z.origin, formularzeile: z.formularzeile ?? null })),
    rueckfragen: r.questions.map((q: Roh) => ({ schluessel: q.schluessel, frage: q.question, norm: q.norm })),
    markierungen: r.markers.map((m: Roh) => ({ schluessel: m.schluessel, titel: m.title, norm: m.norm, ausloeser: m.trigger })),
    abschluss: r.abschluss,
    frist: r.frist,
    fristName: r.frist_bezeichnung,
    naechster: r.next_step,
    ausgelassen: [],
    nichtUnterstuetzt: r.nicht_unterstuetzt,
    stand_hash: r.stand_hash,
    offen: [],
    differenzen: [],
    zm: [],
    abgegeben: r.transmitted,
    kontrollen: art === 'ebilanz' ? (r.bericht?.pruefungen ?? []) : [],
    warnungen: r.warnings ?? [],
    gesellschafter: art === 'feststellung' ? (r.bericht?.gesellschafter ?? []) : [],
    kfzBuchung: art === 'euer' ? (r.bericht?.limited_expenses?.car_booking ?? null) : null,
  }
}

export type Blattzeile = { nr: number | null; bezeichnung: string; wert: string; formularzeile?: string | null }
export type Warnung = { code: string; text: string }

const run = (name: string, p: unknown) => command(name as never, p as never) as Promise<Roh>

export async function freigeben(art: Art, jahr: number, hash: string, extra: { markierungen_gesehen?: boolean; abweichungen_bestaetigt?: boolean }) {
  const r = await run(`${NAMEN[art]}.release`, { year: jahr, hash, checked: true, ...(art === 'ust' ? { abweichungen_bestaetigt: !!extra.abweichungen_bestaetigt } : { markierungen_gesehen: !!extra.markierungen_gesehen }) })
  return (r.warnings ?? []) as Warnung[]
}
/** Starts the Übermittlung by hand: the input sheet in the order of the scheme. */
export async function uebermitteln(art: Art, jahr: number): Promise<{ blatt: Blattzeile[]; warnungen: Warnung[] }> {
  const r = await run(`${NAMEN[art]}.transmit`, { year: jahr })
  const roh: Roh[] = r.eingabeblatt
  return {
    blatt: roh.map((z) => (Array.isArray(z) ? { nr: z[0], bezeichnung: z[1], wert: z[2] } : { nr: z.nr, bezeichnung: z.name, wert: z.wert, formularzeile: z.formularzeile })),
    warnungen: r.warnings ?? [],
  }
}
export const vermerken = (art: Art, jahr: number, transferticket: string) => run(`${NAMEN[art]}.mark_as_transmitted`, { year: jahr, transferticket })
export const extern = (art: Art, jahr: number, transferticket: string, uebermittelt_am: string) => run(`${NAMEN[art]}.record_external`, { year: jahr, transferticket, transmitted_on: uebermittelt_am })
export const angabeSetzen = (art: Art, jahr: number, zeile: string, wert: unknown, grund: string) =>
  run('filing.set_input', { meldungsart: { kst: 'koerperschaftsteuererklaerung', gewst: 'gewerbesteuererklaerung', ebilanz: 'ebilanz', euer: 'einnahmenueberschussrechnung', ust: 'umsatzsteuererklaerung', feststellung: 'feststellungserklaerung', eroeffnungsbilanz: 'eroeffnungsbilanz' }[art], year: jahr, zeile, wert, reason: grund })
/** What `filing.set_input` takes as true or false instead of an amount. */
export const JANEIN = ['verzicht_ruecktrag', 'anteilsuebertragung', 'steuerbilanz_abweichend', 'mehrere_gemeinden', 'rechte_einordnung', 'einlagen_paid_by_year_end', 'steuerfrei', 'gesellschafterwechsel', 'ergaenzungsbilanz']

/** Rückfragen of the EÜR answered by a choice (home office, car); a Betrieb other than the main one suffixes its id. */
const AUSWAHL: Record<string, string[]> = {
  'home_office.room': ['arbeitszimmer', 'arbeitsecke', 'betriebsraum', 'none'],
  'home_office.center': ['yes', 'no'],
  'home_office.choice': ['actual_costs', 'jahrespauschale'],
  'car.assignment': ['gewillkuert', 'privatvermoegen'],
  'car.method': ['one_percent', 'fahrtenbuch'],
  'car.drive': ['combustion', 'electric', 'hybrid'],
}
export const auswahl = (schluessel: string): string[] | undefined => AUSWAHL[schluessel.replace(/\.[0-9a-f-]{36}$/, '')]

/** Line 8 of the Anlage EÜR is the code of the Einkunftsart (2 Gewerbebetrieb, 3 selbständige Arbeit), no amount. */
export const einkunftsart = (art: Art, z: { nr: number | null; wert: string | null }) => (art === 'euer' && z.nr === 8 && z.wert !== null ? Number(z.wert) : null)

/** Feststellungserklärung: the share of the Messbetrag is a percentage, no amount. */
export const prozent = (z: { schluessel: string }) => z.schluessel.endsWith('.prozent')
