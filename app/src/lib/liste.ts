import type { Col, ListParams, Page } from './Table.svelte'

// TEMPORARY until the list queries take the shared parameters: filter, sort and page locally.
export function lokal<T>(rows: T[], p: ListParams, cols: Col<T>[]): Page<T> {
  const col = (k: string) => cols.find((c) => c.key === k)!
  let r = rows.filter((row) => !p.q || cols.some((c) => c.value(row).toLowerCase().includes(p.q!.toLowerCase())))
  for (const [k, v] of Object.entries(p.filter)) r = r.filter((row) => (col(k)?.raw ?? col(k)?.value)?.(row) === v)
  if (p.sort) {
    const desc = p.sort.startsWith('-')
    const c = col(p.sort.replace(/^-/, ''))
    r = [...r].sort((a, b) => c.value(a).localeCompare(c.value(b)) * (desc ? -1 : 1))
  }
  return { rows: r.slice((p.seite - 1) * p.pro, p.seite * p.pro), gesamt: rows.length, gefiltert: r.length }
}
