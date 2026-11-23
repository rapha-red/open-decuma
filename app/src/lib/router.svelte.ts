// Hash routes (`#/konto/unternehmen?sort=name`), so the embedded app needs no server fallback.
// Tabs, sheets and table filters are part of the route and survive a reload.

function parse() {
  const raw = location.hash.slice(1) || '/'
  const [path, qs = ''] = raw.split('?')
  return { path: path.replace(/\/+$/, '') || '/', query: Object.fromEntries(new URLSearchParams(qs)) as Record<string, string> }
}

export const route = $state(parse())

addEventListener('hashchange', () => Object.assign(route, parse()))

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
