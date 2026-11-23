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

export type Warnung = { code: string; text: string }

/** A refusal of the instance as it arrived: its stable code, what is wrong and what to do next. */
export class Problem extends Error {
  code: string
  detail: string
  next_step?: string
  status: number
  constructor(p: { code: string; detail?: string; next_step?: string; status?: number; title?: string }) {
    super(p.detail ?? p.title ?? p.code)
    this.code = p.code
    this.detail = p.detail ?? p.title ?? p.code
    this.next_step = p.next_step
    this.status = p.status ?? 0
  }
}

/** The active Mandant; every request after a switch names the new one only. */
export const mandantHeader = { id: '' as string }

/** Called when a request finds no valid session, so the shell can lead to the sign-in. */
export const onSessionEnded = { fn: () => {} }

async function call(kind: 'commands' | 'queries', name: string, payload: unknown, opts: { idempotencyKey?: string; begruendung?: string } = {}) {
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    'Accept-Language': lang(),
    // The custom header marks a request of the app; the instance refuses state changes from the
    // browser without it, so a foreign page cannot trigger a Command with the cookie.
    'X-Decuma-Client': 'web',
  }
  if (mandantHeader.id) headers['Decuma-Mandant'] = mandantHeader.id
  // TEMPORARY until the session cookie exists on the instance: the token of sitzung.anmelden.
  const tmp = sessionStorage.getItem('decuma.tmp')
  if (tmp) headers['Authorization'] = `Bearer ${tmp}`
  if (opts.idempotencyKey) headers['Idempotency-Key'] = opts.idempotencyKey
  const body: Record<string, unknown> = { payload: payload ?? {} }
  if (opts.begruendung) body.begruendung = opts.begruendung
  let res: Response
  try {
    res = await fetch(`/v1/${kind}/${name}`, { method: 'POST', headers, body: JSON.stringify(body), credentials: 'same-origin' })
  } catch {
    throw new Problem({ code: 'offline' })
  }
  const text = await res.text()
  const json = text ? JSON.parse(text) : null
  if (!res.ok) {
    const p = new Problem({ status: res.status, ...(json ?? { code: 'internal' }) })
    if (p.code === 'not_authenticated' && name !== 'sitzung.anmelden') onSessionEnded.fn()
    throw p
  }
  return json
}

export function command<N extends CommandName>(
  name: N,
  payload: Payload<CmdOp<N>>,
  opts?: { idempotencyKey?: string; begruendung?: string },
): Promise<Result<CmdOp<N>> & { warnungen?: Warnung[] }> {
  return call('commands', name, payload, opts)
}

export function query<N extends QueryName>(name: N, payload: Payload<QryOp<N>>): Promise<Result<QryOp<N>>> {
  return call('queries', name, payload)
}

// TEMPORARY: Commands of the backend half of this ticket, before they are in openapi.json.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const pending = (kind: 'commands' | 'queries', name: string, payload: unknown = {}): Promise<any> => call(kind, name, payload)
