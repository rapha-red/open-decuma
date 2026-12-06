// Shared fixtures of the browser tests: the instance as base URL, a check that the app requests
// no other origin, the accessibility check, and setup through the same API the app uses.
import { test as base, expect, type Page, type APIRequestContext } from '@playwright/test'
import AxeBuilder from '@axe-core/playwright'
import { createHash, createHmac, randomUUID } from 'node:crypto'
import { crc32, deflateSync } from 'node:zlib'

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

/** A Kasse for cash payments ("bar" needs one, Books 4 D-279). */
export async function kasse(r: APIRequestContext, h: Record<string, string>) {
  const k = await api(r, 'commands', 'cash_box.create', { name: 'Kasse', anfangsbestand: '1000.00', eroeffnet_am: '2026-01-01' }, h)
  if (k.status !== 200) throw new Error(JSON.stringify(k.body))
}

export const neueAdresse = () => `test-${randomUUID().slice(0, 8)}@example.com`

/** An Account with a confirmed address, signed in in the browser context of the page. */
export async function konto(page: Page, opts: { mandant?: string; sprache?: 'de' | 'en' } = {}) {
  const email = neueAdresse()
  const r = page.request
  expect((await api(r, 'commands', 'account.register', { email, password: PASSWORT })).status).toBe(200)
  const token = new URL((await link(r, email)).replace('/#/', '/')).searchParams.get('token')
  expect((await api(r, 'commands', 'account.confirm_email', { token })).status).toBe(200)
  expect((await api(r, 'commands', 'session.sign_in', { email, password: PASSWORT })).status).toBe(200)
  // the onboarding asks the name; an Account of a test has it, as after the onboarding
  await api(r, 'commands', 'account.set_data', { ...(opts.sprache && { language: opts.sprache }), display_name: 'Erika Muster' })
  let mandant: string | undefined
  if (opts.mandant) {
    const m = await api(r, 'commands', 'mandant.create', { display_name: opts.mandant, mandantenart: 'juristische_person', rechtsform: 'gmbh' })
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

/** A synthetic PNG of a page (grey paper with lines of "text" and one random line, different on
 * every call) that meets the quality limits of the instance (ADR 0053); `unscharf` blurs it below
 * the sharpness limit. */
export function png({ unscharf = false } = {}): Buffer {
  const chunk = (typ: string, d: Buffer) => {
    const len = Buffer.alloc(4)
    len.writeUInt32BE(d.length)
    const td = Buffer.concat([Buffer.from(typ), d])
    const crc = Buffer.alloc(4)
    crc.writeUInt32BE(crc32(td))
    return Buffer.concat([len, td, crc])
  }
  const [w, h] = [900, 1272]
  const kopf = Buffer.alloc(13)
  kopf.writeUInt32BE(w, 0)
  kopf.writeUInt32BE(h, 4)
  kopf[8] = 8
  kopf[9] = 0
  const zufall = 60 + Math.floor(Math.random() * (h - 120))
  const grau = new Uint8Array(w * h).fill(235)
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const zeile = Math.floor(y / 50)
      const text = y % 50 < 18 && y > 80 && y < h - 80 && x > 70 && x < 70 + 300 + ((zeile * 97) % 450)
      if (text || (y === zufall && x > 60 && x < w - 60)) grau[y * w + x] = y === zufall ? Math.floor(Math.random() * 120) : 30
    }
  if (unscharf) {
    // A box blur of 25 px, rows then columns.
    const r = 12
    for (const [n, m, at] of [[h, w, (i: number, j: number) => i * w + j], [w, h, (i: number, j: number) => j * w + i]] as const) {
      for (let i = 0; i < n; i++) {
        const z = Array.from({ length: m }, (_, j) => grau[at(i, j)])
        for (let j = 0; j < m; j++) {
          let s = 0
          for (let k = -r; k <= r; k++) s += z[Math.min(m - 1, Math.max(0, j + k))]
          grau[at(i, j)] = Math.round(s / (2 * r + 1))
        }
      }
    }
  }
  const zeilen = Array.from({ length: h }, (_, y) => Buffer.concat([Buffer.from([0]), Buffer.from(grau.subarray(y * w, (y + 1) * w))]))
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', kopf), chunk('IDAT', deflateSync(Buffer.concat(zeilen))), chunk('IEND', Buffer.alloc(0))])
}
/** A small synthetic PDF, different on every call. */
export const pdf = () => Buffer.from(`%PDF-1.4\n% ${randomUUID()}\n1 0 obj <<>> endobj\ntrailer <<>>\n%%EOF\n`)
export const sha256 = (b: Buffer) => createHash('sha256').update(b).digest('hex')

/** Stores a file through the file route and delivers it as one Beleg; returns the answer. */
export async function einliefern(r: APIRequestContext, mandant: string, seiten: Buffer[], typ = 'image/png') {
  const hashes: string[] = []
  for (const b of seiten) {
    const res = await r.post('/v1/files', { headers: { 'X-Decuma-Client': 'web', 'Decuma-Mandant': mandant, 'Content-Type': typ }, data: b })
    expect(res.status(), await res.text()).toBe(200)
    hashes.push((await res.json()).hash)
  }
  const e = await api(r, 'commands', 'beleg.deliver', { pages: hashes }, { 'Decuma-Mandant': mandant })
  expect(e.status, JSON.stringify(e.body)).toBe(200)
  return e.body
}

/** The answer of the OCR fake for a Beleg whose first page is this file (`decuma dev --lesung fake`). */
export async function lesung(r: APIRequestContext, datei: Buffer, felder: unknown) {
  const res = await r.put(`/dev/lesung/${sha256(datei)}`, { data: { felder } })
  expect(res.status(), await res.text()).toBeLessThan(300)
}

/** The shared step-up sheet of a critical Command (ADR 0036): sets the second factor up in the
 * sheet at the instance time and goes on where the person was. */
export async function stepUp(page: Page, passwort = PASSWORT) {
  const s = page.getByRole('dialog', { name: 'Erst den zweiten Faktor einrichten' })
  const zeit = Date.parse((await (await page.request.get('/health')).json()).time)
  await expect(s).toBeVisible()
  await s.locator('#faktor-pw').fill(passwort)
  await s.getByRole('button', { name: 'Weiter' }).click()
  const geheimnis = (await s.getByTestId('totp-geheimnis').innerText()).trim()
  await s.getByLabel('Code', { exact: true }).fill(totp(geheimnis, zeit))
  await s.getByRole('button', { name: 'Bestätigen' }).click()
  await s.getByLabel('Ich habe die Codes gesichert').check()
  await s.getByRole('button', { name: 'Weiter' }).click()
  await expect(s).toBeHidden()
}

/** Switches the second factor on for the signed-in Account, at the instance time; returns the secret.
 * Critical Commands (Freigabe, API-Schlüssel, deletion, password) need it (ADR 0036). */
export async function faktorAn(r: APIRequestContext) {
  const f = await api(r, 'commands', 'account.second_factor.set_up', { password: PASSWORT })
  expect(f.status, JSON.stringify(f.body)).toBe(200)
  const zeit = Date.parse((await (await r.get('/health')).json()).time)
  const b = await api(r, 'commands', 'account.second_factor.confirm', { code: totp(f.body.secret, zeit) })
  expect(b.status, JSON.stringify(b.body)).toBe(200)
  return f.body.secret as string
}
