/**
 * The Jobs panel, in a browser that lays it out.
 *
 * Driven against the gallery's in-memory queue, so every mutation here really
 * changes what the next read returns — a purge that says it deleted rows has to
 * leave a table that shows fewer.
 *
 * What this catches that the unit suite cannot: the stylesheet actually loading, a
 * drawer that opens over the page rather than behind it, and a modal that a click
 * can reach.
 */
import { expect, test } from './fixtures'
import type { Locator, Page } from './fixtures'

/** The panel's own root, so nothing here can match the chart gallery above it. */
function panel(page: Page): Locator {
  return page.getByTestId('panel')
}

/** Click one of the panel's eight tabs by name. */
async function openTab(page: Page, name: string): Promise<void> {
  await panel(page).locator('.queue-tab', { hasText: name }).first().click()
}

test.beforeEach(async ({ page }) => {
  await page.goto('/')
  await panel(page).scrollIntoViewIfNeeded()
})

test('the panel renders, styled, with all eight tabs', async ({ page }) => {
  await expect(panel(page).locator('.queue-tab')).toHaveCount(8)
  await expect(panel(page).locator('.queue-panel-title h2')).toHaveText('Jobs')
  // The stylesheet is what turns the tab strip into a tab strip. Without it the
  // markup still renders and the page looks broken.
  const display = await panel(page)
    .locator('.queue-tabs')
    .evaluate((el) => getComputedStyle(el).display)
  expect(display).toBe('flex')
})

test('the brand mark inherits the surrounding text colour', async ({ page }) => {
  const fill = await panel(page)
    .locator('.queue-brand-mark svg path')
    .first()
    .evaluate((el) => getComputedStyle(el).fill)
  expect(fill).not.toBe('none')
})

test('the Overview shows the timeline, the totals and the live processes', async ({ page }) => {
  // Four count facets, not one chart with four overlapping areas — see TimelinePanel for why.
  await expect(panel(page).locator('.queue-facet')).toHaveCount(4)
  await expect(panel(page).locator('.queue-timeline svg.charts-svg').first()).toBeVisible()
  await expect(panel(page).locator('.queue-timeline-totals')).toContainText('enqueued')
  await expect(panel(page).locator('.queue-summary .queue-chip')).toHaveCount(6)
  await expect(panel(page).locator('.queue-procs-table tbody tr')).toHaveCount(3)
})

test('the timeline zooms to a dragged window and resets', async ({ page }) => {
  const plot = panel(page).locator('.charts-plot-area').first()
  await plot.scrollIntoViewIfNeeded()
  const box = await plot.boundingBox()
  if (box === null) {
    throw new Error('the plot has no box — the page did not lay out')
  }
  const y = box.y + box.height / 2
  await page.mouse.move(box.x + box.width * 0.3, y)
  await page.mouse.down()
  await page.mouse.move(box.x + box.width * 0.7, y, { steps: 8 })
  await page.mouse.up()
  await expect(panel(page).locator('.charts-period', { hasText: 'Reset' })).toBeVisible()
  await panel(page).locator('.charts-period', { hasText: 'Reset' }).click()
  await expect(panel(page).locator('.charts-period', { hasText: 'Reset' })).toHaveCount(0)
})

test('the collapsible metric panels open on demand', async ({ page }) => {
  const resources = panel(page).locator('.queue-perqueue', { hasText: 'Resources' })
  await expect(resources.locator('.queue-metrics-card')).toHaveCount(0)
  await resources.locator('.queue-perqueue-head').click()
  await expect(resources.locator('.queue-metrics-card')).toHaveCount(5)
  await expect(resources.locator('svg.charts-svg').first()).toBeVisible()
})

test('every metric section can be pointed at a different period', async ({ page }) => {
  // The Timeline had a period control and the other three sections did not — they were fixed to
  // the last hour, which is useless for the question these panels exist to answer: what did it
  // look like when it broke.
  for (const name of ['Resources', 'DB health', 'Per-queue metrics']) {
    const section = panel(page).locator('.queue-perqueue', { hasText: name })
    await section.locator('.queue-perqueue-head').click()
    await expect(section.locator('.charts-plot-area').first()).toBeVisible()

    const firstLabel = () => section.locator('.charts-x-tick').first().innerText()
    const hour = await firstLabel()
    await section.locator('.charts-period', { hasText: '5m' }).first().click()
    await expect
      .poll(firstLabel, { message: `${name} must refetch a shorter period` })
      .not.toBe(hour)

    // And pressing a period button must not collapse the section it belongs to.
    await expect(section.locator('.charts-plot-area').first()).toBeVisible()
    await section.locator('.queue-perqueue-head').click()
  }
})

test('a section-wide window can be stepped without closing the section', async ({ page }) => {
  const section = panel(page).locator('.queue-perqueue', { hasText: 'Resources' })
  await section.locator('.queue-perqueue-head').click()
  const plot = section.locator('.charts-plot-area').first()
  await plot.scrollIntoViewIfNeeded()
  const box = (await plot.boundingBox())!
  const y = box.y + box.height / 2
  await page.mouse.move(box.x + box.width * 0.3, y)
  await page.mouse.down()
  await page.mouse.move(box.x + box.width * 0.65, y, { steps: 8 })
  await page.mouse.up()

  const controls = section.locator('.charts-window-controls')
  await expect(controls).toBeVisible()
  const zoomed = await section.locator('.charts-x-tick').first().innerText()

  // The controls live inside the header, whose click toggles the section — so a step used to
  // collapse the very charts being navigated.
  await controls.locator('.charts-zoom-step').nth(1).click()
  await expect(plot).toBeVisible()
  await expect
    .poll(() => section.locator('.charts-x-tick').first().innerText())
    .not.toBe(zoomed)
})

test('a chart expands into a modal and closes again', async ({ page }) => {
  const db = panel(page).locator('.queue-perqueue', { hasText: 'DB health' })
  await db.locator('.queue-perqueue-head').click()
  await db.locator('.queue-chart-expand').first().click()
  const modal = panel(page).locator('.queue-chart-modal')
  await expect(modal).toBeVisible()
  // The modal has to sit above the panel, not behind it.
  const z = await modal.evaluate((el) => Number(getComputedStyle(el).zIndex))
  expect(z).toBeGreaterThan(0)
  await modal.locator('.queue-chart-modal-close').click()
  await expect(modal).toHaveCount(0)
})

test('the Jobs tab filters, pages and opens a drawer', async ({ page }) => {
  await openTab(page, 'Jobs')
  await expect(panel(page).locator('.queue-jobs-row')).toHaveCount(50)
  const total = await panel(page).locator('.queue-jobs-total').textContent()

  await panel(page).locator('.queue-subtab', { hasText: 'Dead' }).click()
  await expect(panel(page).locator('.queue-jobs-total')).not.toHaveText(total ?? '')
  await expect(panel(page).locator('.queue-badge.is-dead').first()).toBeVisible()

  await panel(page).locator('.queue-jobs-clear').click()
  await panel(page).locator('.queue-page-btn', { hasText: 'Next' }).click()
  await expect(panel(page).locator('.queue-page-label')).toContainText('51–100')

  await panel(page).locator('.queue-jobs-row').first().click()
  await expect(panel(page).locator('.queue-drawer')).toBeVisible()
  await expect(panel(page).locator('.queue-drawer-payload')).toContainText('example.test')
  await panel(page).locator('.queue-drawer-close').click()
  await expect(panel(page).locator('.queue-drawer')).toHaveCount(0)
})

test('ticking rows enables the bulk buttons, and retrying clears the selection', async ({
  page,
}) => {
  await openTab(page, 'Jobs')
  await panel(page).locator('.queue-jobs-row .queue-jobs-checkcol input').first().check()
  await expect(panel(page).locator('.queue-jobs-selected')).toHaveText('Selected 1')
  await panel(page).locator('.queue-bulk-btn', { hasText: 'Retry' }).click()
  await expect(panel(page).locator('.queue-jobs-selected')).toHaveText('Selected 0')
})

test('purging asks first, and the modal is reachable', async ({ page }) => {
  await openTab(page, 'Jobs')
  await panel(page).locator('.queue-subtab', { hasText: 'Done' }).click()
  const before = await panel(page).locator('.queue-jobs-total').textContent()
  await panel(page).locator('.queue-jobs-purge').click()
  const modal = panel(page).locator('.queue-confirm')
  await expect(modal).toBeVisible()
  await expect(modal).toContainText('not just the rows visible on screen')
  await modal.locator('.queue-confirm-go').click()
  await expect(panel(page).locator('.queue-jobs-total')).not.toHaveText(before ?? '')
})

test('cancelling a purge changes nothing', async ({ page }) => {
  // CONTROL for the case above: the modal is a decision point, not a formality.
  await openTab(page, 'Jobs')
  await panel(page).locator('.queue-subtab', { hasText: 'Dead' }).click()
  const before = await panel(page).locator('.queue-jobs-total').textContent()
  await panel(page).locator('.queue-jobs-purge').click()
  await panel(page).locator('.queue-confirm-cancel').click()
  await expect(panel(page).locator('.queue-confirm')).toHaveCount(0)
  await expect(panel(page).locator('.queue-jobs-total')).toHaveText(before ?? '')
})

test('the Scheduled tab counts down and runs a job now', async ({ page }) => {
  await openTab(page, 'Scheduled')
  const rows = panel(page).locator('.queue-scheduled-row')
  await expect(rows.first()).toBeVisible()
  await expect(rows.first().locator('.queue-scheduled-relative')).toContainText('in ')
  const before = await rows.count()
  await rows.first().locator('.queue-scheduled-run-now').click()
  await expect(rows).toHaveCount(before - 1)
})

test('the Retries and Dead tabs each show their own rows', async ({ page }) => {
  await openTab(page, 'Retries')
  await expect(panel(page).locator('.queue-failed.is-retries')).toBeVisible()
  await expect(panel(page).locator('.queue-failed-row').first()).toBeVisible()
  await openTab(page, 'Dead')
  await expect(panel(page).locator('.queue-failed.is-dead')).toBeVisible()
  await expect(panel(page).locator('.queue-failed-title')).toContainText('☠ Dead')
})

test('retrying every dead job names the queues first, then empties the tab', async ({ page }) => {
  await openTab(page, 'Dead')
  await panel(page).locator('.queue-failed-retry-all').click()
  // Across every queue, the confirmation lists the queues it reaches.
  const modal = panel(page).locator('.queue-confirm')
  await expect(modal).toContainText('Retry every `dead` job in:')
  await expect(modal).toContainText('default (')
  await modal.locator('.queue-confirm-go').click()
  await expect(panel(page).locator('.queue-panel-note')).toContainText('Requeued')
  await expect(panel(page).locator('.queue-empty')).toContainText('exhausted its retries')
})

test('the Retries tab scopes its bulk actions to one queue', async ({ page }) => {
  await openTab(page, 'Retries')
  await panel(page).locator('.queue-failed-scope').selectOption('mail')
  await expect(panel(page).locator('.queue-failed-row td:first-child')).toHaveText(
    Array(await panel(page).locator('.queue-failed-row').count()).fill('mail'),
  )
  await panel(page).locator('.queue-jobs-purge').click()
  await expect(panel(page).locator('.queue-confirm')).toContainText('in `mail`')
  await panel(page).locator('.queue-confirm-cancel').click()
})

test('the Cron tab pauses, edits and fires a schedule', async ({ page }) => {
  await openTab(page, 'Cron')
  const row = panel(page).locator('.queue-cron-row').first()
  await expect(row.locator('.queue-cron-name')).toHaveText('nightly-reindex')

  await row.locator('.queue-cron-toggle').click()
  await expect(row.locator('.queue-cron-toggle')).toHaveText('Resume')
  await expect(row).toHaveClass(/is-paused/)

  await row.locator('.queue-cron-expr-input').fill('*/15 * * * *')
  await row.locator('.queue-cron-save').click()
  await expect(row.locator('.queue-cron-expr-input')).toHaveValue('*/15 * * * *')

  await row.locator('.queue-cron-run').click()
  await expect(row.locator('.queue-cron-run')).toHaveText('Queued ✓')
})

test('a cron schedule’s last error is visible', async ({ page }) => {
  await openTab(page, 'Cron')
  await expect(panel(page).locator('.queue-cron-err')).toContainText('SMTP timeout')
})

test('the Queues tab pauses a queue and changes its worker count', async ({ page }) => {
  await openTab(page, 'Queues')
  const card = panel(page).locator('.queue-card').first()
  await expect(card.locator('.queue-card-name')).toHaveText('default')
  await expect(card.locator('.queue-card-dot')).toHaveClass(/is-live/)

  await card.locator('.queue-card-pause').click()
  await expect(card.locator('.queue-card-pause')).toHaveText('Resume')
  await expect(card.locator('.queue-card-dot')).toHaveClass(/is-paused/)
  // The button still has focus here, which must not hold back the next answer.
  await card.locator('.queue-card-pause').click()
  await expect(card.locator('.queue-card-pause')).toHaveText('Pause')
  await expect(card.locator('.queue-card-dot')).toHaveClass(/is-live/)

  await card.locator('.queue-card-workers input').fill('3')
  await card.locator('.queue-card-workers input').blur()
  await expect(card.locator('.queue-card-meta')).toContainText('slots 3 ')
})

test('the Queues tab keeps one retention edit while the next field is edited', async ({ page }) => {
  await openTab(page, 'Queues')
  const days = panel(page).locator('.queue-card').first().locator('.queue-card-retain input')
  await days.nth(0).fill('9')
  // Tabbing on keeps a field focused, so no poll is applied between the two saves.
  await days.nth(0).press('Tab')
  await expect(days.nth(1)).toBeFocused()
  await days.nth(1).fill('12')
  await days.nth(1).blur()
  // Leaving the tab and coming back redraws the card from the server's answer.
  await openTab(page, 'Overview')
  await openTab(page, 'Queues')
  await expect(days.nth(0)).toHaveValue('9')
  await expect(days.nth(1)).toHaveValue('12')
})

test('the Workers tab warns about a queue nobody is running', async ({ page }) => {
  await openTab(page, 'Workers')
  const banner = panel(page).locator('.worker-unassigned')
  await expect(banner).toBeVisible()
  await expect(banner).toContainText('reports')
  await expect(panel(page).locator('.worker-card')).toHaveCount(2)
  await expect(panel(page).locator('.worker-dot').first()).toHaveClass(/is-ok/)
  await expect(panel(page).locator('.worker-dot').nth(1)).toHaveClass(/is-down/)
})

test('the demo button enqueues a job the table then shows', async ({ page }) => {
  await openTab(page, 'Jobs')
  await panel(page).locator('.queue-filter-search').fill('demo')
  await expect(panel(page).locator('.queue-jobs-total')).toHaveText('0 matching')
  await panel(page).locator('.queue-demo-btn').click()
  await expect(panel(page).locator('.queue-jobs-total')).toHaveText('1 matching')
})

test('the gallery offers a way back to whatever is hosting it', async ({ page }) => {
  // The gallery's own base, not the host's: `/` alone redirects here anyway.
  await page.goto('/forge/queues')
  // Reached at a deep tab, in a fresh tab, there is no history to go back through.
  const home = page.locator('a.home')
  await expect(home).toBeVisible()
  expect(await home.getAttribute('href')).toBe('/')
})

test('the gallery names the queue it is driving', async ({ page }) => {
  await page.goto('/forge/')
  // The default build has no server, and must not imply it has one: a panel that looks
  // right against a fixture written to make it look right has proved nothing.
  await expect(page.locator('.fake')).toContainText('In-memory fake')
  await expect(page.locator('.live')).toHaveCount(0)
})
