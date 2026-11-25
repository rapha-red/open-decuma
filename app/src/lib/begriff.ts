// The one place that decides what the app calls a Mandant (D-290). "Mandant" stays the term of the
// API and the data; a person who keeps the books of one business or one household is addressed
// with "dein Unternehmen" or "dein Haushalt". Only Accounts that serve several (the answer
// "mehrere", more than one Mandant, a Berater Zugriff) see "Mandant". `t()` fills the placeholders
// below, so a text says `{m_pos_acc}` and never names the noun itself.
import { app, berater, kanzleiDa } from './app.svelte'
import { gruppe } from './mandant'

export type Begriff = 'unternehmen' | 'haushalt' | 'mandant'

export function begriff(): Begriff {
  if (app.account?.nutzung === 'mehrere' || app.mandanten.length > 1 || kanzleiDa() || berater()) return 'mandant'
  // One Mandant: its kind speaks, the stated use only before there is one.
  if (app.info) return gruppe(app.info) === 'privat' ? 'haushalt' : 'unternehmen'
  return app.account?.nutzung === 'haushalt' ? 'haushalt' : 'unternehmen'
}

type Fall = 'nom' | 'akk' | 'dat' | 'gen'
const FAELLE: Fall[] = ['nom', 'akk', 'dat', 'gen']
// Noun: gender, singular by case, plural (dative plural separately).
const NOMEN = {
  unternehmen: { g: 'n', sg: ['Unternehmen', 'Unternehmen', 'Unternehmen', 'Unternehmens'], pl: 'Unternehmen', pld: 'Unternehmen' },
  haushalt: { g: 'm', sg: ['Haushalt', 'Haushalt', 'Haushalt', 'Haushalts'], pl: 'Haushalte', pld: 'Haushalten' },
  mandant: { g: 'm', sg: ['Mandant', 'Mandanten', 'Mandanten', 'Mandanten'], pl: 'Mandanten', pld: 'Mandanten' },
} as const
// Determiner by [masculine, neuter] and case.
const ARTIKEL: Record<string, Record<'m' | 'n', string[]>> = {
  def: { m: ['der', 'den', 'dem', 'des'], n: ['das', 'das', 'dem', 'des'] },
  pos: { m: ['dein', 'deinen', 'deinem', 'deines'], n: ['dein', 'dein', 'deinem', 'deines'] },
  dem: { m: ['dieser', 'diesen', 'diesem', 'dieses'], n: ['dieses', 'dieses', 'diesem', 'dieses'] },
  ein: { m: ['ein', 'einen', 'einem', 'eines'], n: ['ein', 'ein', 'einem', 'eines'] },
  weit: { m: ['weiterer', 'weiteren', 'weiterem', 'weiteren'], n: ['weiteres', 'weiteres', 'weiterem', 'weiteren'] },
}
const EN = {
  unternehmen: ['business', 'businesses'],
  haushalt: ['household', 'households'],
  mandant: ['client', 'clients'],
} as const
const EN_ARTIKEL: Record<string, string> = { def: 'the', pos: 'your', dem: 'this', ein: 'a', weit: 'another' }

/** `m` (bare noun), `mn` (plural), `mn_dat` (dative plural), `m_<pos|def|dem|ein|weit>_<nom|akk|dat|gen>`;
 * a capital M starts a sentence. Undefined when the name is no such placeholder. */
export function wort(name: string, lang: 'de' | 'en'): string | undefined {
  const [kopf, art, fall] = name.split('_')
  if (kopf.toLowerCase() !== 'm' && kopf.toLowerCase() !== 'mn') return undefined
  const b = begriff()
  const n = NOMEN[b]
  let r: string
  if (art === undefined) r = lang === 'de' ? (kopf.toLowerCase() === 'm' ? n.sg[0] : n.pl) : EN[b][kopf.toLowerCase() === 'm' ? 0 : 1]
  else if (art === 'dat' && kopf.toLowerCase() === 'mn') r = lang === 'de' ? n.pld : EN[b][1]
  else {
    const i = FAELLE.indexOf(fall as Fall)
    if (!(art in ARTIKEL) || i < 0) return undefined
    r = lang === 'de' ? `${ARTIKEL[art][n.g][i]} ${n.sg[i]}` : `${EN_ARTIKEL[art]} ${EN[b][0]}`
  }
  return kopf[0] === 'M' ? r[0].toUpperCase() + r.slice(1) : r
}
