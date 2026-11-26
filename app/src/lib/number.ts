// A number typed in the UI language as the API's one canonical form: a plain decimal with a dot and
// no grouping ("1234.56"). German "1.234,56" and English "1,234.56" both become "1234.56"; the
// grouping sign before other than three digits can only be a decimal sign ("1.5" typed in German).
// Text that is no number stays as typed, so the instance refuses it with its message.
// Checked by scripts/check-number.ts (npm run check).
export function canonicalNumber(text: string, locale: 'de' | 'en'): string {
  const s = text.trim().replace(/[\s €%]/g, '')
  const [g, d] = locale === 'de' ? ['\\.', ','] : [',', '\\.']
  const grouped = new RegExp(`^-?[1-9]\\d{0,2}(${g}\\d{3})+(${d}\\d+)?$`)
  const plain = new RegExp(`^-?\\d+(${d}\\d+)?$`)
  const otherDecimal = new RegExp(`^-?\\d+${g}(\\d{1,2}|\\d{4,})$`)
  if (grouped.test(s) || plain.test(s)) return s.replace(new RegExp(g, 'g'), '').replace(new RegExp(d), '.')
  if (otherDecimal.test(s)) return s.replace(new RegExp(g), '.')
  return s
}
