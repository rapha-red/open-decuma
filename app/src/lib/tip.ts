// The one tooltip mechanism: hover after 300 ms, keyboard focus at once, tap on touch, Escape
// closes. The text is also tied to the element as its description, for assistive technology.
let bubble: HTMLDivElement | null = null
let owner: HTMLElement | null = null
let n = 0

function el() {
  if (!bubble) {
    bubble = document.createElement('div')
    bubble.className = 'tip'
    bubble.setAttribute('aria-hidden', 'true')
    bubble.hidden = true
    document.body.append(bubble)
    addEventListener('keydown', (e) => e.key === 'Escape' && hide())
    addEventListener('pointerdown', (e) => owner && !owner.contains(e.target as Node) && hide(), true)
    addEventListener('scroll', () => hide(), true)
  }
  return bubble
}

function show(node: HTMLElement, text: string) {
  const b = el()
  owner = node
  b.textContent = text
  b.hidden = false
  const r = node.getBoundingClientRect()
  const w = b.offsetWidth
  const left = Math.max(8, Math.min(r.left + r.width / 2 - w / 2, innerWidth - w - 8))
  const below = r.bottom + 8 + b.offsetHeight < innerHeight
  b.style.left = `${left}px`
  b.style.top = `${below ? r.bottom + 8 : r.top - b.offsetHeight - 8}px`
}

function hide() {
  if (bubble) bubble.hidden = true
  owner = null
}

export function tip(node: HTMLElement, text: string | undefined) {
  let current = text
  const desc = document.createElement('span')
  desc.id = `tip-${++n}`
  desc.className = 'sr'
  const sync = () => {
    desc.textContent = current ?? ''
    if (current) node.setAttribute('aria-describedby', desc.id)
    else node.removeAttribute('aria-describedby')
  }
  desc.hidden = true // referenced by aria-describedby, which reads hidden text too
  document.body.append(desc)
  sync()
  let timer: ReturnType<typeof setTimeout> | undefined
  const enter = (e: PointerEvent) => {
    if (e.pointerType === 'touch' || !current) return
    timer = setTimeout(() => show(node, current!), 300)
  }
  const leave = () => {
    clearTimeout(timer)
    if (owner === node) hide()
  }
  const focus = () => current && node.matches(':focus-visible') && show(node, current)
  const tap = (e: PointerEvent) => {
    if (e.pointerType !== 'touch' || !current) return
    if (owner === node) hide()
    else show(node, current)
  }
  node.addEventListener('pointerenter', enter)
  node.addEventListener('pointerleave', leave)
  node.addEventListener('focus', focus)
  node.addEventListener('blur', leave)
  node.addEventListener('pointerup', tap)
  return {
    update(t: string | undefined) {
      current = t
      sync()
    },
    destroy() {
      leave()
      desc.remove()
      node.removeEventListener('pointerenter', enter)
      node.removeEventListener('pointerleave', leave)
      node.removeEventListener('focus', focus)
      node.removeEventListener('blur', leave)
      node.removeEventListener('pointerup', tap)
    },
  }
}
