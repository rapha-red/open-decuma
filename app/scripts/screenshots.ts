// The README screenshots (docs/assets/ustva.png, uebersicht.png): a throwaway `decuma dev` with
// the Muster GmbH seed at a fixed clock, at which the Voranmeldung of the last month waits for its
// Freigabe; 1440x900 at device scale 2, light (the app has one theme). Run by scripts/screenshots.sh.
import { chromium } from '@playwright/test'
import { resolve } from 'node:path'
import { starte } from '../tests/instanz.ts'

const CLOCK = '2026-12-04T09:00:00Z'
const MELDUNG = 'ustva-2026-11'
const OUT = resolve(import.meta.dirname, '../../docs/assets')

const { url, stop } = await starte(['--clock', CLOCK])
const browser = await chromium.launch()
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, locale: 'de-DE', timezoneId: 'Europe/Berlin', reducedMotion: 'reduce', baseURL: url })
  const post = async (kind: string, name: string, payload: unknown = {}) => {
    const r = await page.request.post(`/v1/${kind}/${name}`, { headers: { 'X-Decuma-Client': 'web' }, data: { payload } })
    if (!r.ok()) throw new Error(`${name}: ${r.status()} ${await r.text()}`)
    return r.json()
  }
  await post('commands', 'session.sign_in', { email: 'erika.muster@example.com', password: 'muster-passwort-2026' }) // synthetic seed password, leakguard: allow
  const shot = async (hash: string, file: string, ready: string) => {
    await page.goto(`/#/${hash}`)
    await page.getByText(ready, { exact: false }).first().waitFor()
    await page.evaluate(() => document.fonts.ready)
    await page.screenshot({ path: `${OUT}/${file}`, animations: 'disabled', caret: 'hide' })
    console.log(`wrote docs/assets/${file}`)
  }
  await shot(`steuern/${MELDUNG}`, 'ustva.png', 'bereit zur Freigabe')
  await shot('startseite', 'uebersicht.png', 'Nächste Fristen')
} finally {
  await browser.close()
  await stop()
}
