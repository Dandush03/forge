import { defineConfig, devices } from '@playwright/test'

/**
 * Browser tests for the Vue ports, driven against the gallery.
 *
 * The chart's whole reason to exist is what a pointer does to it, and a headless
 * DOM cannot answer that: `happy-dom` reports every element as a zero-sized box, so
 * the unit tests have to stub `getBoundingClientRect` and therefore assert against
 * a box nobody laid out. This suite is where real layout, real hit-testing and real
 * CSS are checked.
 *
 * `webServer` builds and serves the gallery, so a run cannot pass against a stale
 * bundle sitting in `dist/`.
 */
export default defineConfig({
  testDir: './e2e',
  fullyParallel: true,
  // A retried flake is a bug that stays hidden. Failures fail.
  retries: 0,
  forbidOnly: !!process.env.CI,
  reporter: process.env.CI ? [['github'], ['list']] : [['list']],
  use: {
    baseURL: 'http://127.0.0.1:5180',
    trace: 'retain-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
  webServer: {
    command: 'pnpm --filter @dandush03/preview exec vite build && pnpm --filter @dandush03/preview exec vite preview',
    url: 'http://127.0.0.1:5180',
    reuseExistingServer: !process.env.CI,
    timeout: 120_000,
  },
})
