// The one list of major features announced for the beta and marked "kommt bald". Such a feature
// has no Command, no route of its own and no control that acts. Nothing else carries the label.
import type { Key } from './strings'

export const BALD = {
  einkommensteuer: { titel: 'bald.est.titel', zeile: 'bald.est.zeile' },
} as const satisfies Record<string, { titel: Key; zeile: Key }>

export type BaldId = keyof typeof BALD
