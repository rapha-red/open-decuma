// Fails when the six code fields (src/lib/code.ts) stop following typing, pasting and Backspace.
// Run by `npm run check`.
import { eintragen, zurueck } from '../src/lib/code.ts'

const leer = ['', '', '', '', '', '']
const fehler: string[] = []
const gleich = (was: string, ist: unknown, soll: unknown) => JSON.stringify(ist) !== JSON.stringify(soll) && fehler.push(`${was}: ${JSON.stringify(ist)}, expected ${JSON.stringify(soll)}`)

gleich('paste fills all six', eintragen(leer, 0, ' 123 456 '), { ziffern: ['1', '2', '3', '4', '5', '6'], fokus: 5 })
gleich('a digit moves on', eintragen(leer, 2, '7'), { ziffern: ['', '', '7', '', '', ''], fokus: 3 })
gleich('no digit, no move', eintragen(['1', '', '', '', '', ''], 1, 'a'), { ziffern: ['1', '', '', '', '', ''], fokus: 1 })
gleich('Backspace on an empty field goes back', zurueck(['1', '2', '', '', '', ''], 2), { ziffern: ['1', '', '', '', '', ''], fokus: 1 })
gleich('Backspace on a digit stays', zurueck(['1', '2', '', '', '', ''], 1), null)

if (fehler.length) {
  console.error(fehler.join('\n'))
  process.exit(1)
}
console.log('code: six fields follow paste, typing and Backspace')
