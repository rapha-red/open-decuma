// What the Steuern screens share: the shapes of Filing 1 (https://decuma.de/en/docs/developers/app-contract, sections
// "Filing 1" and "Filing 1: Fristen"), the calls by name, and how a state reads.
import { command, query, type QueryName, type QueryResult, type Schemas } from './api'
import { t, hat, monat } from './i18n.svelte'
import { darfFreigeben } from './app.svelte'
import type { Key } from './strings'

type S = Schemas
import { zeitraumName } from './lohn'
export type Frist = S['Frist']
export type Fundstelle = S['Fundstelle']
export type Schritt = S['MeldungSchritt']
export type Zustand = 'entwurf' | 'freigegeben' | 'uebermittelt' | 'berichtigung_noetig' | 'entfaellt'
export type Kennzahlwert = S['Kennzahlwert']
export type Beitrag = S['Beitrag']
export type Rundungsparameter = S['Rundungsparameter']
/** The generated shape, with the few fields the OpenAPI document leaves open narrowed. */
export type Meldung = Omit<S['Meldung'], 'stand' | 'state' | 'organkreis'> & { stand: { werte: Record<string, string> }; state: Zustand; organkreis: 'offen' | 'ja' | 'nein' | 'wechsel' }
export type Meldungszeile = Omit<S['Meldungszeile'], 'state'> & { state: Zustand }
export type Eingabeblatt = Omit<S['EingabeblattAusgabe'], 'period'> & { period: { von: string; bis: string; name: string } }
export type Einstellungen = S['EinstellungenAusgabe']
export type Formular = S['FormularAusgabe']

/** A query of Filing 1 read as the narrowed shape above. */
export const lesen = <T>(name: QueryName, payload: unknown) => query(name, payload as never) as Promise<T>
export const ausfuehren = command

export const meldungLesen = (meldung: string) => lesen<Meldung>('filing.get', { meldung })
export const meldungListe = () => lesen<{ rows: Meldungszeile[]; next_step: Schritt | null }>('filing.list', { per_page: 500 })

/** The Meldung of a Frist: `2026-12` is `ustva-2026-12`, `2026-Q4` is `ustva-2026-Q4`, a Zusammenfassende Meldung `zm-2026-Q4`; none for a Frist without a Meldung (an Einspruchsfrist). */
export function meldungVon(f: Frist): string | undefined {
  if (f.meldungsart === 'einkommensteuer') return 'est-' + f.period.kennung
  if (f.meldungsart === 'zusammenfassende_meldung') return 'zm-' + f.period.kennung
  if (f.meldungsart === 'umsatzsteuer_voranmeldung') return 'ustva-' + f.period.kennung
}
/** A key unique among the Fristen of every kind. */
export const fristKey = (f: Frist) => meldungVon(f) ?? `${f.meldungsart}-${f.period.kennung}-${f.due_on}`

/** The yearly returns of frist.list (by Rechtsform): their screen `#/steuern/<prefix>-<year>` and title. */
const JAHRESERKLAERUNG: Record<string, [string, Key]> = {
  umsatzsteuererklaerung: ['ust', 'je.titel.ust'],
  koerperschaftsteuererklaerung: ['kst', 'je.titel.kst'],
  gewerbesteuererklaerung: ['gewst', 'je.titel.gewst'],
  feststellungserklaerung: ['feststellung', 'frist.titel.feststellung'],
}

/** The page of a Frist of the Verwaltung; none for a Meldung. */
export const fristZiel = (f: Frist) =>
  f.meldungsart === 'umsatzsteuer_voranmeldung' || f.meldungsart === 'einkommensteuer'
    ? undefined
    : JAHRESERKLAERUNG[f.meldungsart]
      ? `#/steuern/${JAHRESERKLAERUNG[f.meldungsart][0]}-${f.period.kennung}`
      : f.meldungsart === 'vorauszahlung' || f.meldungsart === 'vorauszahlungsbescheid'
      ? '#/steuern/verwaltung/zahlungen'
      : f.meldungsart === 'einspruchsfrist'
      ? `#/steuern/verwaltung/post${f.bescheid_id ? '/' + f.bescheid_id : ''}`
      : f.meldungsart === 'feststellung' || f.meldungsart === 'offenlegung'
        ? '#/steuern/jahresabschluss'
        : (LOHN_ZIEL[f.meldungsart]?.(f) ?? '#/steuern/verwaltung')

/** The payroll Fristen lead to the Lohn screens. */
const LOHN_ZIEL: Record<string, (f: Frist) => string> = {
  lohnsteuer_anmeldung: (f) => '#/lohn/meldungen/lsta-' + f.period.kennung,
  beitragsnachweis: () => '#/lohn/meldungen',
  sv_meldung: () => '#/lohn/meldungen',
  elstam: () => '#/lohn/beschaeftigte',
}

/** The name of the Meldung of a Frist, for a period that has no Meldung yet; any other kind names itself. */
export function fristTitel(f: Frist) {
  const k = f.period.kennung
  if (f.meldungsart === 'einkommensteuer') return t('frist.titel.est', { jahr: k })
  if (f.meldungsart === 'zusammenfassende_meldung') return t('frist.titel.zm', { zeitraum: k })
  if (f.meldungsart === 'einspruchsfrist') return t('frist.titel.einspruch', { bescheid: k })
  if (f.meldungsart === 'vorauszahlung') {
    // The row of tax_payment.plan: `vz-<steuerart>-<year>-<n>`.
    const [, st, jahr, n] = k.split('-')
    return t('frist.titel.vz', { steuer: hat(`vw.st.${st}`) ? t(`vw.st.${st}` as Key) : st, nr: ['I', 'II', 'III', 'IV'][Number(n) - 1] ?? n, jahr })
  }
  if (f.meldungsart === 'vorauszahlungsbescheid') {
    // The hint of the payment plan: `<steuerart>-<year>`.
    const [st, jahr] = k.split('-')
    return t('frist.titel.vzb', { steuer: hat(`vw.st.${st}`) ? t(`vw.st.${st}` as Key) : st, jahr })
  }
  if (JAHRESERKLAERUNG[f.meldungsart]) return t(JAHRESERKLAERUNG[f.meldungsart][1], { jahr: k })
  if (f.meldungsart === 'lohnsteuer_anmeldung') return t('lohn.lsta.titel', { zeitraum: zeitraumName(k) })
  const [j, p] = k.split('-')
  if (f.meldungsart !== 'umsatzsteuer_voranmeldung' || !p) return k
  return p.startsWith('Q') ? t('frist.titel.quartal', { q: p.slice(1), jahr: j }) : t('frist.titel.monat', { monat: monat(Number(p)), jahr: j })
}

/** How a state reads, on the Meldung, in the list, in the Fristen and on the Startseite. */
export const zustandText = (z: Zustand | undefined, schritt?: string) => standText(standKey(z, schritt))
/** The state a row shows, as a key: `bereit` for an Entwurf whose step is the Freigabe. */
export const standKey = (z: string | undefined, schritt?: string) => (z === 'entwurf' && schritt === 'freigeben' ? 'bereit' : (z ?? 'offen'))
export const standText = (k: string) => t(k === 'wartet_auf_jahresabschluss' ? 'je.zustand.wartet' : (`zustand.${k}` as Key))
/** The colour class of a state: accent when ready for the Freigabe, attention while work waits, none when done. */
export const zustandKlasse = (z: Zustand | undefined, schritt?: string) => (z === 'entwurf' && schritt === 'freigeben' ? 'an' : z === 'entwurf' || z === 'freigegeben' || z === 'berichtigung_noetig' ? 'attn' : z === 'entfaellt' ? 'hollow' : '')

/** How the Meldung of a Frist reads in a list of Fristen: its real state once the day has passed
 *  (erledigt when transmitted, überfällig while not), else the state of the Meldung. */
export function fristStand(f: Frist, z: { state: Zustand; action: { code: string } } | undefined) {
  if (f.lage === 'erledigt') return { text: t('frist.erledigt'), klasse: '' }
  if (f.lage === 'abgelaufen' && z?.state !== 'uebermittelt' && z?.state !== 'entfaellt') return { text: t('frist.ueberfaellig.kurz'), klasse: 'attn' }
  return { text: zustandText(z?.state, z?.action.code), klasse: zustandKlasse(z?.state, z?.action.code) }
}

/** The step is the Freigabe and this person may not give it: no button leads there. */
export const freigabeFremd = (s: Schritt | null | undefined) => (s?.code === 'freigeben' || s?.code === 'berichtigen') && !darfFreigeben()
/** The action label of a step code; the text of the step comes from the instance. */
export const aktion = (s: Schritt | null | undefined) => (s && s.href && !freigabeFremd(s) ? t(`schritt.${s.code}` as Key) : '')

/** A plain label of a Kennzahl (the key the Formulardefinition names), else the official wording. */
export function labelVon(k: { label: string; name: string }) {
  return hat(k.label) ? t(k.label as Key) : k.name
}

/** A rounding parameter in words: "Bemessungsgrundlage in vollen Euro: kaufmännisch gerundet". */
export function rundung(r: Rundungsparameter) {
  const w = (k: string, fallback: string) => (hat(k) ? t(k as Key) : fallback)
  return t('meldung.rundung', { name: w(`rundung.${r.name}`, r.name), wert: w(`rundung.wert.${r.wert}`, r.wert) })
}

export type Zm = QueryResult<'zusammenfassende_meldung.get'>
export const zmLesen = (meldung: string) => query('zusammenfassende_meldung.get', { meldung })
