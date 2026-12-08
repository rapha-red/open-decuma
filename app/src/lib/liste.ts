// The list queries share one parameter schema (Listenabfrage) and one answer (Liste), so the
// table and an API caller get the same rows; the CSV export is the same query with a format.
import { query, nachBetrieb, type Schemas } from './api'
import type { ListParams, Page } from './Table.svelte'

export type ListName = 'team.list' | 'mandant.overview' | 'rule.list' | 'webhook.deliveries' | 'event.list' | 'notification.list' | 'confirmation.list' | 'mandant.list' | 'api_key.list' | 'session.list' | 'inbox.list' | 'beleg.list' | 'journal.list' | 'bank_transaction.list' | 'open_item.list' | 'business_partner.list' | 'product.list' | 'invoice.list' | 'quote.list' | 'recurring_invoice.list' | 'dunning_notice.list' | 'history.list' | 'cost_center.list' | 'recurring_expense.list' | 'incoming_invoice.list'
type Liste<T> = { rows: T[]; total: number; all: number; page: number; per_page: number; csv: string | null }

export function abfrage(p: Partial<ListParams>, format?: 'csv' | 'xlsx' | 'pdf'): Schemas['Listenabfrage'] {
  return {
    text: p.q,
    von: p.von,
    bis: p.bis,
    filter: p.filter && Object.keys(p.filter).length ? Object.fromEntries(Object.entries(p.filter).map(([k, v]) => [k, Array.isArray(v) ? v : [v]])) : undefined,
    sorting: p.sort,
    page: p.seite,
    per_page: p.pro,
    format,
  }
}

export async function liste<T>(name: ListName, p: Partial<ListParams>): Promise<Page<T>> {
  const r = (await query(name, abfrage(p))) as unknown as Liste<T>
  let alle = r.all
  // In one Betrieb of several, "all" means the Betrieb's rows (asked once more when filters narrow them).
  if (nachBetrieb(name)) {
    const eng = p.q || p.von || p.bis || (p.filter && Object.keys(p.filter).length)
    alle = eng ? ((await query(name, { per_page: 1 })) as unknown as Liste<T>).total : r.total
  }
  return { rows: r.rows, gesamt: alle, gefiltert: r.total, roh: r }
}

/** Every row of the list as the instance builds the CSV, saved as a file. */
export async function csv(name: ListName, p: ListParams, datei: string) {
  const r = (await query(name, abfrage({ ...p, seite: undefined, pro: undefined }, 'csv'))) as unknown as Liste<unknown>
  speichern(new Blob([r.csv ?? ''], { type: 'text/csv' }), datei)
}

/** Every row of the list as Excel or PDF, produced by the instance (the same file an agent gets). */
export async function datei(name: ListName, p: ListParams, format: 'xlsx' | 'pdf') {
  const r = (await query(name, abfrage({ ...p, seite: undefined, pro: undefined }, format))) as unknown as { file?: { file_name: string; media_type: string; content: string } | null }
  if (r.file) speichern(new Blob([Uint8Array.from(atob(r.file.content), (c) => c.charCodeAt(0))], { type: r.file.media_type }), r.file.file_name)
}

export function speichern(blob: Blob, datei: string) {
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = datei
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
