// Every text of the app is a key of the one map in strings.ts with German and English side by
// side. The browser language decides; Konto > Du > Sprache overrides it for the Account.
import { S, type Key } from './strings'

export type Lang = 'de' | 'en'

function stored(): Lang | null {
  try {
    const v = localStorage.getItem('decuma.sprache')
    return v === 'de' || v === 'en' ? v : null
  } catch {
    return null
  }
}

const browser: Lang = navigator.language?.toLowerCase().startsWith('de') ? 'de' : 'en'
const state = $state<{ lang: Lang }>({ lang: stored() ?? browser })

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
export function t(key: Key, vars: Record<string, string | number> = {}): string {
  return S[key][state.lang].replace(/\{(\w+)\}/g, (_, k) => String(vars[k] ?? ''))
}

/** The knowledge-base document a consequence line comes from (shown in a tooltip). */
export const quelle = (key: Key): string | undefined => (S[key] as { quelle?: string }).quelle

export function datum(iso: string | null | undefined, withTime = false): string {
  if (!iso) return ''
  const d = new Date(iso.length === 10 ? iso + 'T00:00:00' : iso)
  return new Intl.DateTimeFormat(state.lang === 'de' ? 'de-DE' : 'en-GB', {
    day: 'numeric',
    month: 'short',
    year: 'numeric',
    ...(withTime ? { hour: '2-digit', minute: '2-digit' } : {}),
  }).format(d)
}

export const monat = (m: number) => new Intl.DateTimeFormat(state.lang === 'de' ? 'de-DE' : 'en-GB', { month: 'long' }).format(new Date(2000, m - 1, 1))
