// Tabs on a phone (prototype pattern): the row runs from edge to edge with 44 px targets. When the
// tabs still do not fit (a hosted build adds a Konto tab, long German labels), the row wraps instead
// of scrolling, so no tab is ever cut at the edge, whatever the count.
export function reiter(nav: HTMLElement) {
  const messen = () => {
    nav.classList.remove('umbruch')
    if (nav.scrollWidth > nav.clientWidth + 1) nav.classList.add('umbruch')
  }
  const ro = new ResizeObserver(messen)
  ro.observe(nav)
  const mo = new MutationObserver(messen)
  mo.observe(nav, { childList: true, subtree: true, characterData: true })
  messen()
  return { destroy: () => (ro.disconnect(), mo.disconnect()) }
}
