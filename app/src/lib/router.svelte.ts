// Hash routes (`#/konto/unternehmen?sort=name`), so the embedded app needs no server fallback.
// Tabs, sheets and table filters are part of the route and survive a reload.
import { merken, querweg, type Herkunft } from './woher.ts'

function parse() {
  const raw = location.hash.slice(1) || '/'
  const [path, qs = ''] = raw.split('?')
  return { path: path.replace(/\/+$/, '') || '/', query: Object.fromEntries(new URLSearchParams(qs)) as Record<string, string> }
}

export const route = $state(parse())

/** Where each page was entered from (lib/woher.ts), for the way back of a page reached by a cross link. */
export const herkunft: Record<string, Herkunft> = $state({})

// The name of the page being left, as it is shown: its area in the navigation and its tab or title.
function seitenName() {
  const text = (sel: string) => document.querySelector(sel)?.textContent?.trim()
  return [text('nav.side a[aria-current="page"] .lbl'), text('main nav.tabs a[aria-current="page"]') ?? text('main .crumbs [aria-current="page"]')].filter(Boolean).join(' › ')
}

addEventListener('hashchange', () => {
  // Read before the route changes: the page left is still on screen.
  const neu = parse()
  merken(herkunft, { path: route.path, hash: href(route.path, route.query), name: seitenName() }, neu.path)
  Object.assign(route, neu)
})

export const href = (path: string, query: Record<string, string | undefined> = {}) => {
  const q = new URLSearchParams(Object.entries(query).filter(([, v]) => v !== undefined && v !== '') as [string, string][]).toString()
  return '#' + path + (q ? '?' + q : '')
}

/** Navigates to a route; a leading `#` (an href) is accepted too. */
export function go(path: string, query: Record<string, string | undefined> = {}) {
  location.hash = href(path.replace(/^#/, ''), query)
}

/** Changes the query of the current route in place (filters, sorting, page). */
export function setQuery(patch: Record<string, string | undefined>) {
  const next = { ...route.query, ...patch }
  history.replaceState(null, '', href(route.path, next))
  Object.assign(route, parse())
}

export const seg = () => route.path.split('/').filter(Boolean)

/** The way back of the current page when it was reached by a cross link, else null. */
export const quer = (zurueck: string) => querweg(herkunft, route.path, zurueck)
