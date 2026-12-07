// Bankzugang (#42, ADR 0058): what the bank sends back to /bank/callback, the status a person sees
// per Bankzugang, and the counts of a read. Shared by the bank picker, the callback page, the Bank
// sheet, the Bankumsatz table and the Kontoblatt of a Bankkonto.
import type { Schemas } from './api'
import { app, verwaltet } from './app.svelte'
import { t, datum } from './i18n.svelte'
import { heute } from './mandant'
import type { Key } from './strings'

export type Zugang = Schemas['BankConnection']
export type Stand = 'aktiv' | 'laeuftab' | 'abgelaufen' | 'fehler'
type Gelesen = { rows_new: number; rows_known: number; rows_before_start: number }

/** Whether the installation has a provider of the consent port: otherwise no "Bank verbinden". */
export const verfuegbar = () => !!app.links.bank_connection
/** Whether the app offers a way into the bank picker ("Bank verbinden", "Neu verbinden"): a
 * provider exists and the installation's policy lets the caller start on this Mandant. */
export const startbar = () => verfuegbar() && app.bankStart

// ---- the callback: read once before the app mounts (main.ts), then gone from the address ----

let antwort: { state?: string; code?: string; error?: string } | null = null

/** The bank sends the account holder to `/bank/callback?state=..&code=..` (or `error`). The query is
 * taken into memory and removed from the address at once, so it is never shown, kept in the
 * history or sent on; the app continues at its hash route. */
export function rueckkehrLesen() {
  if (location.pathname !== '/bank/callback') return
  const q = new URLSearchParams(location.search)
  antwort = { state: q.get('state') ?? undefined, code: q.get('code') ?? undefined, error: q.get('error') ?? undefined }
  history.replaceState(null, '', '/#/bank/callback')
  // The router read the address when it was imported (before this ran): it follows the new hash.
  dispatchEvent(new HashChangeEvent('hashchange'))
}

/** The answer of the bank, once: a second call (a remount, a reload) finds none. */
export function rueckkehr() {
  const a = antwort
  antwort = null
  return a?.state ? a : null
}

// ---- status ----

/** The status as a person reads it: the consent ended (or was withdrawn at the bank), a failing
 * read, the end within 14 days (the instance's `expiring`), else active. */
export const stand = (z: Zugang): Stand =>
  z.status === 'expired' || z.end_reason === 'revoked_at_bank'
    ? 'abgelaufen'
    : z.failure_count > 0
      ? 'fehler'
      : z.status === 'expiring'
        ? 'laeuftab'
        : 'aktiv'

/** The Bankzugänge a person sees: the active ones, and those whose consent ended until a newer one
 * renews them. Pending, failed, superseded and disconnected ones are history only. */
export const sichtbar = (l: Zugang[]) =>
  l.filter(
    (z) =>
      (z.state === 'active' || z.state === 'expired' || z.end_reason === 'revoked_at_bank') &&
      !l.some((n) => n.renews === z.bank_connection_id && n.state === 'active'),
  )

const tage = (bis: string) => Math.max(0, Math.round((Date.parse(bis.slice(0, 10)) - Date.parse(heute())) / 86_400_000))

/** The status word ("Läuft ab am ..." with its date). */
export const standText = (z: Zugang) => t(`bzg.s.${stand(z)}` as Key, { datum: datum(z.valid_until) })

/** One line: what is the case and the next step. */
export function zeile(z: Zugang): string {
  const s = stand(z)
  const naechster = z.next_attempt_at ? datum(z.next_attempt_at, true) : ''
  // "Verbinde neu" only to a person the app offers "Neu verbinden" to.
  const neu = startbar() && verwaltet()
  if (s === 'abgelaufen') return t(neu ? 'bzg.z.abgelaufen' : 'bzg.z.abgelaufen.info', { datum: datum(z.ended_at ?? z.valid_until) })
  if (s === 'fehler') return naechster ? t('bzg.z.fehler', { naechster }) : t(neu ? 'bzg.z.fehler.jetzt' : 'bzg.z.fehler.jetzt.info')
  const abruf = z.last_success_at ? t('bzg.z.abruf', { letzter: datum(z.last_success_at, true), naechster }) : t('bzg.z.abruf.erster', { naechster })
  return s === 'laeuftab' && z.valid_until ? `${t(neu ? 'bzg.z.laeuftab' : 'bzg.z.laeuftab.info', { n: tage(z.valid_until) })} ${abruf}` : abruf
}

/** The counts of a read over every account: neu, bekannt, vor Buchhaltungsbeginn (the new lines
 * before the start are part of `rows_new`); never a list. */
export function ergebnis(konten: Gelesen[]) {
  const sum = (k: keyof Gelesen) => konten.reduce((n, a) => n + a[k], 0)
  const vor = sum('rows_before_start')
  return t(vor ? 'bzg.erg' : 'bzg.erg.kurz', { neu: sum('rows_new') - vor, bekannt: sum('rows_known'), vor })
}
