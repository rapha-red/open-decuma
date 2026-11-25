// Every text of the app is a key of the one map in strings.ts with German and English side by
// side. German is the default; English only when the person chose it (the DE/EN switch or Konto > Du > Sprache).
import { S, type Key } from './strings'
import { wort } from './begriff'

export type Lang = 'de' | 'en'

function stored(): Lang | null {
  try {
    const v = localStorage.getItem('decuma.sprache')
    return v === 'de' || v === 'en' ? v : null
  } catch {
    return null
  }
}

// German unless the person chose English (the DE/EN switch or Konto > Du > Sprache); the browser language does not decide.
const state = $state<{ lang: Lang }>({ lang: stored() ?? 'de' })

export const lang = () => state.lang

export function setLang(l: Lang) {
  state.lang = l
  document.documentElement.lang = l
  try {
    localStorage.setItem('decuma.sprache', l)
  } catch {
    /* private mode: the choice lasts for this page */
  }
}
document.documentElement.lang = state.lang

/** The text of a key in the chosen language, with `{name}` placeholders filled. */
/** Whether a key built at run time exists. */
export const hat = (key: string) => key in S

// A key built at run time (`grund.${x}`) may be missing: fall back to German, then to an empty
// text, and never throw, so one unknown code cannot break a screen.
export function t(key: Key, vars: Record<string, string | number> = {}): string {
  const e = S[key] as { de: string; en: string } | undefined
  if (!e) console.warn('missing text', key)
  return (e?.[state.lang] ?? e?.de ?? '')
    .replace(/\{(\w+)\?([^|{}]*)\|([^{}]*)\}/g, (_, k, one, many) => (Number(vars[k]) === 1 ? one : many)) // plural: {n?Tag|Tagen}
    .replace(/\{(\w+)\}/g, (_, k) => String(vars[k] ?? wort(k, state.lang) ?? ''))
}

export function datum(iso: string | null | undefined, withTime = false): string {
  if (!iso) return ''
  const d = new Date(iso.length === 10 ? iso + 'T00:00:00' : iso)
  return new Intl.DateTimeFormat(state.lang === 'de' ? 'de-DE' : 'en-GB', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    ...(withTime ? { hour: '2-digit', minute: '2-digit' } : {}),
  }).format(d)
}

export const monat = (m: number) => new Intl.DateTimeFormat(state.lang === 'de' ? 'de-DE' : 'en-GB', { month: 'long' }).format(new Date(2000, m - 1, 1))
