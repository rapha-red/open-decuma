// Who did it, in words: "du" for the signed-in person, else the kind of Actor.
import { app } from './app.svelte'
import { t } from './i18n.svelte'
import type { Key } from './strings'

export type Actor = { kind: string; account_id?: string }

export function wer(x: unknown): string {
  const a = x as Actor | null | undefined
  if (!a) return ''
  if (a.kind === 'human') return a.account_id === app.account?.account_id ? t('actor.du') : t('actor.human')
  return t(`actor.${a.kind}` as Key)
}

/** Who did it as a whole phrase after a verb: "von dir", "über die Schnittstelle", "durch eine Regel". */
export function vonWem(x: unknown): string {
  const a = x as Actor | null | undefined
  if (!a) return ''
  if (a.kind === 'human') return a.account_id === app.account?.account_id ? t('actor.von.du') : t('actor.von.human')
  return t(`actor.von.${a.kind}` as Key)
}
