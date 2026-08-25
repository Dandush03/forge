/**
 * The panel on a narrow screen.
 *
 * agendia ships this console to a Tauri app as well as a browser, so a phone and a foldable's
 * **cover** screen are real targets — around 344 CSS pixels, narrower than any desktop breakpoint
 * would think to cover. The check that matters is not "does it look nice" but **does the page
 * scroll sideways**: a horizontally scrolling console means a control the operator cannot reach.
 *
 * Wide tables are allowed to scroll inside their own section. The page body is not.
 */
import { expect, test } from '@playwright/test'
import type { Page } from '@playwright/test'

/**
 * Widths worth holding the line on.
 *
 * The 344 figure is a foldable cover screen; treat it as "the narrowest thing anyone will hold",
 * not as a specific handset's spec sheet.
 */
const WIDTHS = [
  { name: 'foldable cover (344)', width: 344, height: 882 },
  { name: 'phone (390)', width: 390, height: 844 },
  { name: 'foldable open (673)', width: 673, height: 829 },
]

const TABS = ['Overview', 'Jobs', 'Scheduled', 'Retries', 'Dead', 'Cron', 'Queues', 'Workers']

/** How far the document overflows its own viewport, horizontally. */
async function overflow(page: Page): Promise<number> {
  return page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  )
}

for (const size of WIDTHS) {
  test(`no sideways scroll on any tab — ${size.name}`, async ({ page }) => {
    await page.setViewportSize({ width: size.width, height: size.height })
    await page.goto('/')
    const panel = page.getByTestId('panel')
    await panel.scrollIntoViewIfNeeded()

    for (const tab of TABS) {
      await panel.locator('.queue-tab', { hasText: tab }).first().click()
      await page.waitForTimeout(250)
      expect(await overflow(page), `${tab} at ${size.width}px`).toBeLessThanOrEqual(1)
    }
  })

  test(`the metric panels open without overflowing — ${size.name}`, async ({ page }) => {
    await page.setViewportSize({ width: size.width, height: size.height })
    await page.goto('/')
    const panel = page.getByTestId('panel')
    for (const head of await panel.locator('.queue-perqueue-head').all()) {
      await head.click()
    }
    await page.waitForTimeout(800)
    expect(await overflow(page), `expanded at ${size.width}px`).toBeLessThanOrEqual(1)
  })
}

test('the x label count follows the plot width, not the viewport', async ({ page }) => {
  // The viewBox is a fixed 800 units stretched by CSS, so the count has to come from a measured
  // plot. A fixed count is what produced `16:4652` on a mini-chart.
  //
  // Deliberately not "narrower viewport, fewer labels": at 1440 the facets sit four across, so each
  // plot is *narrower* there than at 344 where they are full width. The property is that each plot
  // gets what fits — checked against the live geometry, per plot.
  const PX_PER_LABEL = 64
  for (const width of [344, 390, 673, 1440]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto('/')
    await page.waitForTimeout(400)
    const plots = await page.evaluate(() => {
      return [...document.querySelectorAll('.charts-plot-area')].map((p) => ({
        width: p.getBoundingClientRect().width,
        labels: p.querySelectorAll('.charts-x-tick').length,
      }))
    })
    expect(plots.length, `plots found at ${width}px`).toBeGreaterThan(0)
    for (const plot of plots) {
      const budget = Math.min(Math.max(Math.floor(plot.width / PX_PER_LABEL), 2), 7)
      // `selectXIndices` may add one past the budget to keep both ends — never more.
      expect(plot.labels, `a ${Math.round(plot.width)}px plot at viewport ${width}px`).toBeLessThanOrEqual(
        budget + 1,
      )
      expect(plot.labels).toBeGreaterThanOrEqual(2)
    }
  }
})

test('no two x labels overlap, at any width', async ({ page }) => {
  for (const width of [344, 390, 673, 1440]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto('/')
    await page.waitForTimeout(400)
    const collisions = await page.evaluate(() => {
      const bad: string[] = []
      document.querySelectorAll('.charts-x-axis').forEach((axis) => {
        const boxes = [...axis.querySelectorAll('.charts-x-tick')].map((t) => {
          const r = t.getBoundingClientRect()
          return { left: r.left, right: r.right, text: t.textContent ?? '' }
        })
        boxes.sort((a, b) => a.left - b.left)
        for (let i = 1; i < boxes.length; i += 1) {
          if (boxes[i]!.left < boxes[i - 1]!.right) {
            bad.push(`${boxes[i - 1]!.text}|${boxes[i]!.text}`)
          }
        }
      })
      return bad
    })
    expect(collisions, `overlapping labels at ${width}px`).toEqual([])
  }
})
