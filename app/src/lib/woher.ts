// Where a page was entered from: the place before it (route and the name shown there), unless that
// place lies below the page (a sheet opened and closed again), so the way back survives a sheet.
export type Herkunft = { hash: string; name: string }

export function merken(von: Record<string, Herkunft>, alt: { path: string } & Herkunft, neu: string) {
  if (alt.path !== neu && !alt.path.startsWith(neu + '/')) von[neu] = { hash: alt.hash, name: alt.name }
}

/** The way back of a Steuern subpage reached from another page; null where the page's own way up leads
 * there (the trail's back control or a page above it). */
export function querweg(von: Record<string, Herkunft>, path: string, zurueck: string): Herkunft | null {
  const v = von[path]
  const pfad = (h: string) => h.replace(/^#/, '').split('?')[0]
  if (!path.startsWith('/steuern/') || !v) return null
  return pfad(v.hash) === pfad(zurueck) || path.startsWith(pfad(v.hash) + '/') ? null : v
}
