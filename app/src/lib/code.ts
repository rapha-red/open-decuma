// The six digits of a second-factor code, one per field (lib/CodeFeld.svelte): what typing, pasting
// and Backspace do, and which field has the focus afterwards.
export type Code = { ziffern: string[]; fokus: number }

/** Text typed, pasted or autofilled into field `i`: its digits fill the fields from `i` on. */
export function eintragen(ziffern: string[], i: number, text: string): Code {
  const neu = [...ziffern]
  const d = text.replace(/\D/g, '').slice(0, 6 - i)
  if (!d) {
    neu[i] = ''
    return { ziffern: neu, fokus: i }
  }
  for (let k = 0; k < d.length; k++) neu[i + k] = d[k]
  return { ziffern: neu, fokus: Math.min(i + d.length, 5) }
}

/** Backspace on an empty field clears the one before it and moves there; null where the field handles it. */
export function zurueck(ziffern: string[], i: number): Code | null {
  if (ziffern[i] || i === 0) return null
  const neu = [...ziffern]
  neu[i - 1] = ''
  return { ziffern: neu, fokus: i - 1 }
}
