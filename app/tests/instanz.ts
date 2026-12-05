// Starts a throwaway local instance (`decuma dev --seed muster-gmbh`, OCR fake on) for the browser tests and
// stops it afterwards. The binary serves the built app at its root.
import { spawn } from 'node:child_process'
import { resolve } from 'node:path'

export const BIN = process.env.DECUMA_BIN ?? resolve(import.meta.dirname, '../../target/debug/decuma')

export function starte(args: string[] = [], env: Record<string, string> = {}, seed = 'muster-gmbh'): Promise<{ url: string; db: string; stop: () => Promise<void> }> {
  // The OCR fake answers only for files the test registered (PUT /dev/lesung); any other Beleg is
  // stored unread, as without a provider.
  const child = spawn(BIN, ['dev', '--seed', seed, ...args], { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, DECUMA_READING: 'fake', ...env } })
  const stop = () =>
    new Promise<void>((done) => {
      if (child.exitCode !== null) return done()
      child.once('exit', () => done())
      child.kill('SIGINT')
    })
  return new Promise((ok, fail) => {
    let out = ''
    child.stdout.on('data', (d: Buffer) => {
      out += d.toString()
      // `database` follows `address`: the name of the throwaway database, for a test that has to
      // arrange a state no Command makes any more (dedup.spec.ts).
      const m = out.match(/address (http:\/\/\S+)\ndatabase (\S+)/)
      if (m) ok({ url: m[1], db: m[2], stop })
    })
    child.once('exit', (code) => fail(new Error(`decuma dev exited with ${code}: ${out}`)))
  })
}

export default async function () {
  if (process.env.DECUMA_TEST_URL) return
  const { url, stop } = await starte()
  process.env.DECUMA_TEST_URL = url
  return stop
}
