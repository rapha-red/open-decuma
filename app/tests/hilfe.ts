// Shared fixtures of the browser tests: the instance as base URL, a check that the app requests
// no other origin, the accessibility check, and setup through the same API the app uses.
import { test as base, expect, type Page, type APIRequestContext } from '@playwright/test'
import AxeBuilder from '@axe-core/playwright'
import { createHmac, randomUUID } from 'node:crypto'

export const PASSWORT = 'Muster-Passwort-2026' // synthetic test password, leakguard: allow

export const test = base.extend<{ origins: string[] }>({
  baseURL: async ({}, use) => use(process.env.DECUMA_TEST_URL),
  // The built app requests no origin other than the instance.
  origins: async ({ page, baseURL }, use) => {
    const seen: string[] = []
    page.on('request', (r) => {
      const u = new URL(r.url())
      if (u.protocol !== 'data:' && u.protocol !== 'blob:') seen.push(u.origin)
    })
    await use(seen)
    expect([...new Set(seen)].filter((o) => o !== new URL(baseURL!).origin)).toEqual([])
  },
  page: async ({ page }, use) => use(page),
})
test.beforeEach(({ origins }) => void origins)
export { expect }

/** The automated accessibility check of a screen: no violation of WCAG 2.1 A and AA. */
export async function a11y(page: Page) {
  const r = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).analyze()
  expect(r.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)).toEqual([])
}

/** No element reaches beyond the viewport: no horizontal scrolling. */
export async function keinQuerscrollen(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
}

const web = { 'X-Decuma-Client': 'web', 'Content-Type': 'application/json' }

export async function api(r: APIRequestContext, kind: 'commands' | 'queries', name: string, payload: unknown = {}, headers: Record<string, string> = {}) {
  const res = await r.post(`/v1/${kind}/${name}`, { headers: { ...web, ...headers }, data: { payload } })
  const body = await res.json().catch(() => null)
  return { status: res.status(), body }
}

/** The newest link the mail sink holds for an address. */
export async function link(r: APIRequestContext, email: string): Promise<string> {
  for (let i = 0; i < 50; i++) {
    const post: { an: string; link: string }[] = await (await r.get('/dev/post')).json()
    const m = post.filter((p) => p.an === email).at(-1)
    if (m) return m.link
    await new Promise((ok) => setTimeout(ok, 100))
  }
  throw new Error(`no mail for ${email}`)
}

export const neueAdresse = () => `test-${randomUUID().slice(0, 8)}@example.com`

/** An Account with a confirmed address, signed in in the browser context of the page. */
export async function konto(page: Page, opts: { mandant?: string; sprache?: 'de' | 'en' } = {}) {
  const email = neueAdresse()
  const r = page.request
  expect((await api(r, 'commands', 'account.registrieren', { email, passwort: PASSWORT })).status).toBe(200)
  const token = new URL((await link(r, email)).replace('/#/', '/')).searchParams.get('token')
  expect((await api(r, 'commands', 'account.email_bestaetigen', { token })).status).toBe(200)
  expect((await api(r, 'commands', 'sitzung.anmelden', { email, passwort: PASSWORT })).status).toBe(200)
  if (opts.sprache) await api(r, 'commands', 'account.daten_setzen', { sprache: opts.sprache, anzeigename: 'Erika Muster' })
  let mandant: string | undefined
  if (opts.mandant) {
    const m = await api(r, 'commands', 'mandant.anlegen', { anzeigename: opts.mandant, mandantenart: 'juristische_person' })
    mandant = m.body.mandant_id
  }
  return { email, mandant }
}

/** Signs in through the screen. */
export async function anmelden(page: Page, email: string, passwort = PASSWORT) {
  await page.goto('/#/anmelden')
  await page.getByLabel(/E-Mail-Adresse|E-mail address/).fill(email)
  await page.getByLabel(/^(Passwort|Password)$/).fill(passwort)
  await page.getByRole('button', { name: /^(Anmelden|Sign in)$/ }).click()
}

/** RFC 6238 code (SHA-1, 30 s, 6 digits) for a base32 secret, at the instance time. */
export function totp(geheimnis: string, zeit = Date.now()) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  let bits = ''
  for (const c of geheimnis.replace(/=+$/, '').toUpperCase()) bits += alphabet.indexOf(c).toString(2).padStart(5, '0')
  const key = Buffer.from(bits.match(/.{8}/g)!.map((b) => parseInt(b, 2)))
  const counter = Buffer.alloc(8)
  counter.writeBigUInt64BE(BigInt(Math.floor(zeit / 1000 / 30)))
  const h = createHmac('sha1', key).update(counter).digest()
  const o = h[h.length - 1] & 0xf
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000).padStart(6, '0')
}
