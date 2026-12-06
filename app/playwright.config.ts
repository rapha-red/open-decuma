import { defineConfig } from '@playwright/test'

// Browser tests against a local instance (`decuma dev`, started by tests/instanz.ts) that serves
// the built app. Default: the desktop project (1280 px). The phone project (390 px) only with PW_PHONE=1
// (the full gate sets it): every test runs there too, except those tagged @desktop (copy, logic or a route
// sweep, where the phone layout is not what they check). `npx playwright test --grep @smoke` runs the
// smoke set (9 tests, desktop).
export default defineConfig({
  testDir: 'tests',
  globalSetup: './tests/instanz.ts',
  timeout: 60_000,
  expect: { timeout: 10_000 },
  fullyParallel: true,
  workers: process.env.CI ? 2 : 4,
  retries: 0,
  reporter: [['list']],
  // Motion off, so the accessibility check never measures a sheet halfway in.
  use: { trace: 'retain-on-failure', locale: 'de-DE', reducedMotion: 'reduce' },
  projects: [
    ...(process.env.PW_PHONE
      ? [{ name: 'phone', grepInvert: /@desktop/, use: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } }]
      : []),
    { name: 'desktop', use: { viewport: { width: 1280, height: 860 } } },
  ],
})
