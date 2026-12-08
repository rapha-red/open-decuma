// The one way the app talks to the instance: the registry routes of the REST API, typed from
// the committed OpenAPI document (api.gen.ts, generated; `npm run gen`).
import type { paths, components } from './api.gen'
import { lang } from './i18n.svelte'

type Op<P> = P extends { post: infer O } ? O : never
type Names<K extends string> = { [P in keyof paths]: P extends `/v1/${K}/${infer N}` ? N : never }[keyof paths]
export type CommandName = Names<'commands'>
export type QueryName = Names<'queries'>
type Payload<O> = O extends { requestBody?: { content: { 'application/json': { payload?: infer P } } } } ? P : never
type Result<O> = O extends { responses: { 200: { content: { 'application/json': infer R } } } } ? R : never
type CmdOp<N extends string> = Op<paths[`/v1/commands/${N}` & keyof paths]>
type QryOp<N extends string> = Op<paths[`/v1/queries/${N}` & keyof paths]>
export type Schemas = components['schemas']
export type Warnung = { code: string; text: string; next_command?: string | null }
/** The result of a query, by its name, with the warnings it carries (shown with `Warnungen`). */
export type QueryResult<N extends QueryName> = Result<QryOp<N>> & { warnings?: Warnung[] }

declare const __BEFEHLE__: string[]
declare const __MANDANT_BEFEHLE__: string[]
declare const __BETRIEB_BEFEHLE__: string[]
/** Commands and queries that act on a Mandant; without a chosen one the app does not call them. */
const MANDANT = new Set(__MANDANT_BEFEHLE__)
const bare = [...__BEFEHLE__].sort((x, y) => y.length - x.length).map((n) => n.replace(/\./g, '\\.')).join('|')
const BEFEHL = new RegExp(`\\s*\\([a-z_]{3,}\\.[a-z_]{3,}[^()]*\\)|\\s*\\b(?:${bare})\\b`, 'g')

/** The instance names a Command for agents, in brackets ("(bank_account.update)") or bare; a person
 * never reads Command names (D-262), so the app drops them wherever a text of the instance is shown. */
export const ohneBefehle = (s: string) => {
  const t = s.replace(BEFEHL, '')
  return t === s ? s : t.replace(/\s+([.,;:])/g, '$1')
}

/** A refusal of the instance as it arrived: its stable code, what is wrong and what to do next. */
export class Problem extends Error {
  code: string
  detail: string
  next_step?: string
  status: number
  retry_payload?: { case_id?: string; belegdaten?: { leistungsdatum?: string } }
  constructor(p: { code: string; detail?: string; next_step?: string; status?: number; title?: string; retry_payload?: unknown }) {
    const detail = ohneBefehle(p.detail ?? p.title ?? p.code)
    super(detail)
    this.code = p.code
    this.detail = detail
    this.next_step = p.next_step && ohneBefehle(p.next_step)
    this.status = p.status ?? 0
    this.retry_payload = p.retry_payload as Problem['retry_payload']
  }
}

/** The active Mandant; every request after a switch names the new one only. */
export const mandantHeader = { id: '' as string }

/** The active Betrieb of a Mandant with several (R-F-09), empty otherwise. A call that takes
 * betrieb_id and names none gets it; the Journal and the Belege are filtered to it (a Beleg of no
 * Betrieb stays visible). */
export const aktiverBetrieb = { id: '' as string }
const BETRIEB = new Set(__BETRIEB_BEFEHLE__)
const NACH_BETRIEB = new Set(['journal.list', 'beleg.list'])
/** The list is narrowed to the active Betrieb: its count before the person's filters is the Betrieb's. */
export const nachBetrieb = (name: string) => !!aktiverBetrieb.id && NACH_BETRIEB.has(name)
function imBetrieb(name: string, payload: unknown): unknown {
  const id = aktiverBetrieb.id
  const p = (payload ?? {}) as Record<string, any>
  if (!id || typeof p !== 'object' || Array.isArray(p)) return payload
  if (BETRIEB.has(name) && !('betrieb_id' in p)) return { ...p, betrieb_id: id }
  if (NACH_BETRIEB.has(name) && !p.filter?.betrieb_id) return { ...p, filter: { ...p.filter, betrieb_id: [id, ''] } }
  return payload
}

/** No Mandant is chosen yet: the refusal the app raises itself instead of calling the instance. */
const ohneMandant = (name: string) => {
  if (!mandantHeader.id && MANDANT.has(name)) throw new Problem({ code: 'kein_mandant' })
}

/** Called when a request finds no valid session, so the shell can lead to the sign-in. */
export const onSessionEnded = { fn: () => {} }

/** Called when a critical Command needs the second factor (ADR 0036): sets it up at this moment
 * and resolves true when it is on; the Command is then repeated once. */
export const onZweiterFaktor = { fn: async (): Promise<boolean> => false }

function headers(): Record<string, string> {
  const h: Record<string, string> = {
    'Accept-Language': lang(),
    // The custom header marks a request of the app; the instance accepts the session cookie only
    // together with it, so a foreign page cannot trigger a Command.
    'X-Decuma-Client': 'web',
  }
  if (mandantHeader.id) h['Decuma-Mandant'] = mandantHeader.id
  return h
}

async function problem(res: Response, name: string) {
  const text = await res.text()
  let body = { code: 'internal' }
  try {
    const b = text ? JSON.parse(text) : null
    if (typeof b?.code === 'string') body = b
  } catch {
    /* not the instance's answer: a proxy's page while the instance restarts */
  }
  const p = new Problem({ status: res.status, ...body })
  // Only the instance's definite "no valid session" signs out; a 5xx, a proxy's page or a network
  // error never does.
  if (p.status === 401 && p.code === 'not_authenticated' && name !== 'session.sign_in') onSessionEnded.fn()
  return p
}

/** A file reference of the instance (an export), fetched with the same credentials. */
export async function datei(url: string): Promise<Blob> {
  const res = await fetch(url, { headers: headers(), credentials: 'same-origin' })
  if (!res.ok) throw await problem(res, url)
  return res.blob()
}

/** Stores one file in the Belegablage (the file route next to the registry); returns its hash. */
export async function hochladen(f: File): Promise<Schemas['Abgelegt']> {
  // A HEIC picture often arrives without a media type; the instance checks the content anyway.
  ohneMandant('file.store')
  const typ = f.type || (/\.hei[cf]$/i.test(f.name) ? 'image/heic' : 'application/octet-stream')
  let res: Response
  try {
    res = await fetch('/v1/files', { method: 'POST', headers: { ...headers(), 'Content-Type': typ }, body: f, credentials: 'same-origin' })
  } catch {
    throw new Problem({ code: 'offline' })
  }
  if (!res.ok) throw await problem(res, 'file.store')
  return res.json()
}

async function call(kind: 'commands' | 'queries', name: string, payload: unknown, opts: { idempotencyKey?: string; begruendung?: string; mandant?: string } = {}) {
  ohneMandant(name)
  const h: Record<string, string> = { ...headers(), 'Content-Type': 'application/json' }
  // a Command on another Mandant than the active one ("Zugriff abgeben" in Alle Mandanten)
  if (opts.mandant) h['Decuma-Mandant'] = opts.mandant
  if (opts.idempotencyKey) h['Idempotency-Key'] = opts.idempotencyKey
  const body: Record<string, unknown> = { payload: imBetrieb(name, payload) ?? {} }
  if (opts.begruendung) body.rationale = opts.begruendung
  let res: Response
  try {
    res = await fetch(`/v1/${kind}/${name}`, { method: 'POST', headers: h, body: JSON.stringify(body), credentials: 'same-origin' })
  } catch {
    throw new Problem({ code: 'offline' })
  }
  if (!res.ok) throw await problem(res, name)
  const text = await res.text()
  const r = text ? JSON.parse(text) : null
  if (Array.isArray(r?.warnings)) for (const w of r.warnings as Warnung[]) w.text = ohneBefehle(w.text)
  return r
}

export function command<N extends CommandName>(
  name: N,
  payload: Payload<CmdOp<N>>,
  opts?: { idempotencyKey?: string; begruendung?: string; mandant?: string },
): Promise<Result<CmdOp<N>> & { warnings?: Warnung[] }> {
  return call('commands', name, payload, opts).catch(async (p) => {
    if (p instanceof Problem && p.code === 'second_factor_required' && (await onZweiterFaktor.fn())) return call('commands', name, payload, opts)
    throw p
  })
}

export function query<N extends QueryName>(name: N, payload: Payload<QryOp<N>>): Promise<QueryResult<N>> {
  return call('queries', name, payload)
}

/** An untyped call for the pages of an extension (they name Commands this app does not know). */
export function aufruf(kind: 'commands' | 'queries', name: string, payload: unknown) {
  return kind === 'commands' ? command(name as CommandName, payload as never) : call('queries', name, payload)
}
