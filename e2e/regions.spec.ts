/**
 * The region switcher, and how the panel looks pointed at a relay.
 *
 * The gallery's `regions` section holds two in-memory servers. `eu-west` imitates
 * a `forge-relay` management mount: read-only, payloads hidden, every queue
 * deleting on delivery and never dead. What a browser proves here and the unit
 * suite cannot: the switch really remounts a panel that the page lays out, and the
 * relay view offers no button that the server would refuse.
 */
import { expect, test } from '@playwright/test'
import type { Locator, Page } from '@playwright/test'

function regions(page: Page): Locator {
  return page.getByTestId('regions')
}

async function openTab(page: Page, name: string): Promise<void> {
  await regions(page).locator('.queue-tab', { hasText: name }).first().click()
}

test.beforeEach(async ({ page }) => {
  await page.goto('/')
  await regions(page).scrollIntoViewIfNeeded()
})

test('the switcher starts on the first region, with full access', async ({ page }) => {
  const tabs = regions(page).locator('.queue-region-tab')
  await expect(tabs).toHaveText(['us-east', 'eu-west · relay'])
  await expect(tabs.first()).toHaveClass(/is-active/)
  await expect(tabs.first()).toHaveAttribute('aria-pressed', 'true')
  await expect(regions(page).locator('.queue-demo-btn')).toBeVisible()
  await expect(regions(page).locator('.queue-panel-mode')).toHaveCount(0)
})

test('switching to the relay remounts the panel read-only', async ({ page }) => {
  await regions(page).locator('.queue-region-tab', { hasText: 'eu-west' }).click()
  await expect(regions(page).locator('.queue-region-tab').nth(1)).toHaveClass(/is-active/)
  await expect(regions(page).locator('.queue-panel-mode')).toHaveText([
    'read-only',
    'payloads hidden',
  ])
  await expect(regions(page).locator('.queue-demo-btn')).toHaveCount(0)

  await openTab(page, 'Queues')
  const card = regions(page).locator('.queue-card').first()
  await expect(card.locator('.queue-policy-badge')).toHaveText(['deletes on delivery', 'never dead'])
  await expect(card.locator('.queue-chip-label')).toContainText(['awaiting retry'])
  await expect(card.locator('.queue-chip-label', { hasText: /^done$/ })).toHaveCount(0)
  await expect(card.locator('.queue-card-owned')).toHaveText('set by forge-relay at start')
  await expect(card.locator('input')).toHaveCount(0)
  await expect(card.locator('button')).toHaveCount(0)

  await openTab(page, 'Retries')
  await expect(regions(page).locator('.queue-failed-row').first()).toBeVisible()
  await expect(regions(page).locator('.queue-failed-retry-all')).toHaveCount(0)
  await expect(regions(page).locator('.queue-jobs-purge')).toHaveCount(0)
  await expect(regions(page).locator('.queue-failed-retry')).toHaveCount(0)
  // Never dead: a long retry streak is a count, not "37/5".
  await expect(regions(page).locator('.queue-failed-attempts').first()).toHaveText(/^\d+$/)

  await openTab(page, 'Jobs')
  await expect(regions(page).locator('.queue-jobs-purge')).toHaveCount(0)
  await expect(regions(page).locator('.queue-bulk-btn')).toHaveCount(0)
  await expect(regions(page).locator('.queue-filter-search')).toHaveCount(0)
  await regions(page).locator('.queue-jobs-row').first().click()
  const drawer = page.locator('.queue-drawer')
  await expect(drawer.locator('.queue-drawer-payload-hidden')).toHaveText(
    'Payload hidden by the server.',
  )
  await expect(drawer.locator('.queue-bulk-btn')).toHaveCount(0)
})

test('switching back brings the full-access region back', async ({ page }) => {
  await regions(page).locator('.queue-region-tab', { hasText: 'eu-west' }).click()
  await expect(regions(page).locator('.queue-panel-mode').first()).toHaveText('read-only')
  await regions(page).locator('.queue-region-tab', { hasText: 'us-east' }).click()
  await expect(regions(page).locator('.queue-panel-mode')).toHaveCount(0)
  await expect(regions(page).locator('.queue-demo-btn')).toBeVisible()
})

test('a link can open on the relay region', async ({ page }) => {
  await page.goto('/forge/?region=eu-west#regions')
  await expect(regions(page).locator('.queue-region-tab').nth(1)).toHaveClass(/is-active/)
  await expect(regions(page).locator('.queue-panel-mode').first()).toHaveText('read-only')
})

test('the relay Overview shows its throughput from the aggregate metrics', async ({ page }) => {
  await regions(page).locator('.queue-region-tab', { hasText: 'eu-west' }).click()
  await openTab(page, 'Overview')
  const totals = regions(page).locator('.queue-timeline-totals')
  // Delivered requests leave no `done` row and no event, yet the timeline counts them.
  await expect(totals).toContainText('completed')
  const completed = async () => {
    const m = /(\d+) completed/.exec(await totals.innerText())
    return m === null ? 0 : Number(m[1])
  }
  await expect.poll(completed).toBeGreaterThan(0)
  // A minute's resolution is exact: no note at the default hour.
  await expect(totals.locator('.queue-metrics-sub')).toHaveCount(0)
  // Finer than a minute, the panel says the relay numbers are per minute.
  await regions(page)
    .locator('.queue-timeline .charts-period', { hasText: '5m' })
    .first()
    .click()
  await expect(totals.locator('.queue-metrics-sub')).toHaveText(
    '· delete-on-success queues at 1-minute resolution',
  )
})

test('a relay card counts deliveries and names processes and slots apart', async ({ page }) => {
  await regions(page).locator('.queue-region-tab', { hasText: 'eu-west' }).click()
  await openTab(page, 'Queues')
  const card = regions(page).locator('.queue-card').first()
  await expect(card.locator('.queue-card-meta')).toHaveText(/^\s*processes 1 · slots 37 · in-flight \d+\s*$/)
  await expect(card.locator('.queue-card-workers')).toHaveText('Slots 37')
  const delivered = card.locator('.queue-chip', { hasText: 'delivered (last hour)' })
  await expect(delivered).toHaveCount(1)
  await expect(delivered.locator('.queue-chip-n')).toHaveText(/^[1-9]\d*$/)
})

test('the Jobs tab offers Done only where a done row can exist', async ({ page }) => {
  const subtabs = () => regions(page).locator('.queue-jobs-subtabs .queue-subtab')
  await openTab(page, 'Jobs')
  await expect(subtabs()).toContainText(['Done'])
  await regions(page).locator('.queue-region-tab', { hasText: 'eu-west' }).click()
  await openTab(page, 'Jobs')
  await expect(subtabs()).toHaveText(['All', 'Pending', 'In progress', 'Failed', 'Dead'])
})
