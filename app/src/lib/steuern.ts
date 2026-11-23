// What the Steuern screens share: the shapes of Filing 1 (docs/app-contract.md, sections
// "Filing 1" and "Filing 1: Fristen"), the calls by name, and how a state reads.
import { command, query, type Schemas } from './api'
import { t, monat } from './i18n.svelte'
import type { Key } from './strings'

export type Frist = Schemas['Frist']
export type Fundstelle = { text: string; url: string; abgerufen_am: string }
export type Schritt = { code: string; text: string; href: string | null }
export type Zustand = 'entwurf' | 'freigegeben' | 'uebermittelt' | 'berichtigung_noetig' | 'entfaellt'
export type Beitrag = { buchung_id: string; nummer: number; datum: string; text: string; pos: number; konto: string; steuerschluessel: string | null; rolle: string; betrag: string; meldedatum: string | null; betrieb_id: string; beleg_ids: string[] }
export type Kennzahlwert = {
  schluessel: string
  kennzahl: string | null
  zeile: number
  art: 'bemessungsgrundlage' | 'steuer' | 'vorsteuer' | 'summe' | 'angabe'
  label: string
  bezeichnung: string
  quelle: Fundstelle
  einheit: 'euro' | 'cent'
  exakt: string
  gemeldet: string
  differenz: string
  buchungen: Beitrag[]
  betriebe: { betrieb_id: string; bezeichnung: string; exakt: string }[]
  hinweis: string | null
}
export type Uebermittlung = { uebermittlung_id: string; weg: 'von_hand' | 'extern'; zustand: 'begonnen' | 'angenommen' | 'abgelehnt'; begonnen_am: string; transferticket: string | null; uebermittelt_am: string | null; grund: string | null }
export type Freigabe = { freigabe_id: string; version: number; hash: string; zustand: 'gueltig' | 'verbraucht' | 'verfallen'; von: unknown; am: string; ohne_vorgaenge: string[]; uebermittlung: Uebermittlung | null }
export type Version = { version: number; weg: string; transferticket: string; uebermittelt_am: string; zustand: 'uebermittelt' | 'berichtigt'; werte: Record<string, string>; protokoll: string | null }
export type Abweichung = { schluessel: string; kennzahl: string | null; uebermittelt: string; berechnet: string }
export type Regel = { art: string; kennung: string; gueltig_ab: string; quelle_url: string; abgerufen_am: string; verifikation: unknown }
export type Rundungsparameter = { name: string; wert: string; quelle: Fundstelle; verifiziert: boolean; hinweis: string | null }
export type Meldung = {
  meldung: string
  bezeichnung: string
  zeitraum: { von: string; bis: string; art: 'monat' | 'quartal' }
  besteuerungsart: string | null
  voranmeldungszeitraum: string | null
  kleinunternehmer: boolean | null
  steuernummer: string | null
  zustand: Zustand
  version: number
  berichtigte_anmeldung: boolean
  ergebnis: Kennzahlwert
  kennzahlen: Kennzahlwert[]
  pruefungen: { code: string; kennzahl: string | null; ok: boolean; text: string }[]
  stand: { werte: Record<string, string> }
  stand_hash: string
  formular: { kennung: string; gueltig_ab: string; quelle_url: string; abgerufen_am: string; verifikation: unknown; rundung: Rundungsparameter[] }
  regeln: Regel[]
  offene_vorgaenge: { vorgang_id: string; zustand: string; zeile: string; belegdatum: string | null; wirkung: { zahllast: string } | null }[]
  freigabe: Freigabe | null
  versionen: Version[]
  abweichungen: Abweichung[]
  organkreis: 'offen' | 'ja' | 'nein'
  freigabe_fehlt: Schritt | null
  wege: { weg: 'von_hand'; bezeichnung: string }[]
  frist: Frist | null
  naechster_schritt: Schritt
  ohne_buchungen: boolean
  hinweise: { code: string; text: string }[]
}
export type Meldungszeile = { meldung: string; bezeichnung: string; jahr: string; von: string; bis: string; zustand: Zustand; version: number; betrag: string; frist: Frist | null; transferticket: string | null; uebermittelt_am: string | null; aktion: Schritt }
export type Eingabeblatt = {
  meldung: string
  version: number
  hash: string
  freigabe_id: string
  steuernummer: string
  zeitraum: { von: string; bis: string; bezeichnung: string }
  berichtigte_anmeldung: boolean
  veraltet: boolean
  zeilen: { zeile: number; kennzahl: string | null; label: string; bezeichnung: string; wert: string; wert_roh: string; art: string }[]
}
export type Einstellungen = {
  voranmeldungszeitraum: string | null
  besteuerungsart: string | null
  kleinunternehmer: boolean | null
  finanzamt: string | null
  steuernummer: string | null
  weg: 'von_hand'
  organkreis: 'offen' | 'ja' | 'nein'
  sondervorauszahlungen: { jahr: number; betrag: string; angemeldet_am: string; abzug_in: string; erfasst_am: string }[]
  unter_altem_wert: { meldung: string; version: number; feld: string; damals: string; heute: string }[]
}
export type Formular = { kennung: string; kennzahlen: { schluessel: string; kennzahl: string | null; zeile: number; art: string; label: string; bezeichnung: string; quelle: Fundstelle; einheit?: 'euro' | 'cent' }[] }

// ponytail: the Filing 1 names are called untyped until the backend's OpenAPI lists them; then
// these casts can go and the shapes above come from api.gen.ts.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const lesen = <T>(name: string, payload: unknown) => query(name as any, payload as any) as Promise<T>
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const ausfuehren = <T>(name: string, payload: unknown) => command(name as any, payload as any) as Promise<T & { warnungen?: { code: string; text: string }[] }>

export const meldungLesen = (meldung: string) => lesen<Meldung>('meldung.lesen', { meldung })
export const meldungListe = () => lesen<{ zeilen: Meldungszeile[]; naechster_schritt: Schritt | null }>('meldung.liste', { pro_seite: 500 })

/** The Meldung of a Frist: `2026-12` is `ustva-2026-12`, `2026-Q4` is `ustva-2026-Q4`. */
export const meldungVon = (f: Frist) => 'ustva-' + f.zeitraum.kennung

/** The name of the Meldung of a Frist, for a period that has no Meldung yet. */
export function fristTitel(f: Frist) {
  const [j, p] = f.zeitraum.kennung.split('-')
  return p.startsWith('Q') ? t('frist.titel.quartal', { q: p.slice(1), jahr: j }) : t('frist.titel.monat', { monat: monat(Number(p)), jahr: j })
}

/** How a state reads, on the Meldung, in the list, in the Fristen and on the Startseite. */
export const zustandText = (z: Zustand | undefined, schritt?: string) => (z === 'entwurf' && schritt === 'freigeben' ? t('zustand.bereit') : z ? t(`zustand.${z}` as Key) : t('zustand.offen'))
/** The colour class of a state: accent when ready for the Freigabe, attention while work waits, none when done. */
export const zustandKlasse = (z: Zustand | undefined, schritt?: string) => (z === 'entwurf' && schritt === 'freigeben' ? 'an' : z === 'entwurf' || z === 'freigegeben' || z === 'berichtigung_noetig' ? 'attn' : z === 'entfaellt' ? 'hollow' : '')

/** The action label of a step code; the text of the step comes from the instance. */
export const aktion = (s: Schritt | null | undefined) => (s && s.href ? t(`schritt.${s.code}` as Key) : '')

/** A plain label of a Kennzahl (the key the Formulardefinition names), else the official wording. */
export function labelVon(k: { label: string; bezeichnung: string }) {
  try {
    return t(k.label as Key)
  } catch {
    return k.bezeichnung
  }
}

/** A rounding parameter in words: "Bemessungsgrundlage in vollen Euro: kaufmännisch gerundet". */
export function rundung(r: Rundungsparameter) {
  const w = (k: string, fallback: string) => {
    try {
      return t(k as Key)
    } catch {
      return fallback
    }
  }
  return t('meldung.rundung', { name: w(`rundung.${r.name}`, r.name), wert: w(`rundung.wert.${r.wert}`, r.wert) })
}
