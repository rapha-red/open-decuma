import { defineConfig } from '@playwright/test'

// Browser tests against a local instance (`decuma dev`, started by tests/instanz.ts) that serves
// the built app. Every test runs at 390 px and at 1280 px, except those tagged @desktop: copy, logic
// or a route sweep, where the phone layout is not what they check.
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
    { name: 'phone', grepInvert: /@desktop/, use: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } },
    { name: 'desktop', use: { viewport: { width: 1280, height: 860 } } },
  ],
})
