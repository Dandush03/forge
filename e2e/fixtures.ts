/**
 * Playwright's `test`, failing on anything the browser complains about.
 *
 * A console error or warning, an uncaught exception, or a request that failed or was
 * answered with an error is a defect even when every assertion passes. Vue's own
 * warnings exist only in a development build; to check those too, run the suite
 * against the dev server:
 *
 *     pnpm preview &
 *     pnpm e2e
 */
import { test as base } from '@playwright/test'

export { expect } from '@playwright/test'
export type { Locator, Page } from '@playwright/test'

export const test = base.extend<{ quietBrowser: void }>({
  quietBrowser: [
    async ({ page }, use) => {
      const complaints: string[] = []
      page.on('console', (message) => {
        if (message.type() === 'error' || message.type() === 'warning') {
          complaints.push(`console ${message.type()}: ${message.text()}`)
        }
      })
      page.on('pageerror', (error) => complaints.push(`uncaught: ${error.message}`))
      page.on('requestfailed', (request) => {
        const reason = request.failure()?.errorText ?? 'unknown'
        // A navigation or an unmount cancels what is in flight; that is not a failure.
        if (reason !== 'net::ERR_ABORTED') {
          complaints.push(`request failed: ${request.url()} (${reason})`)
        }
      })
      page.on('response', (response) => {
        if (response.status() >= 400) {
          complaints.push(`HTTP ${response.status()}: ${response.url()}`)
        }
      })
      await use()
      base.expect(complaints, 'the browser must not complain').toEqual([])
    },
    { auto: true },
  ],
})
