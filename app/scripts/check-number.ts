// Fails when a typed number is not read as the UI language means it (src/lib/number.ts): one table
// per language; "never 15 for 1.5". Run by `npm run check`.
import { canonicalNumber } from '../src/lib/number.ts'

const faelle: Record<'de' | 'en', [string, string][]> = {
  de: [['1,5', '1.5'], ['1.5', '1.5'], ['1.234,56', '1234.56'], ['1.000', '1000'], ['1,000', '1.000'], ['-3.000,00 €', '-3000.00'], ['119.00', '119.00'], ['2,9 %', '2.9'], ['abc', 'abc']],
  en: [['1.5', '1.5'], ['1,5', '1.5'], ['1,234.56', '1234.56'], ['1,000', '1000'], ['1.000', '1.000'], ['-3,000.00', '-3000.00'], ['abc', 'abc']],
}
const fehler: string[] = []
for (const [l, fs] of Object.entries(faelle) as ['de' | 'en', [string, string][]][])
  for (const [ein, soll] of fs) if (canonicalNumber(ein, l) !== soll) fehler.push(`${l} "${ein}": ${canonicalNumber(ein, l)}, expected ${soll}`)
if (fehler.length) {
  console.error(fehler.join('\n'))
  process.exit(1)
}
console.log(`numbers: ${faelle.de.length + faelle.en.length} typed forms read as their language means`)
