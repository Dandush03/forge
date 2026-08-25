/**
 * The chart, in a browser that actually lays it out.
 *
 * Everything here needs real geometry: a hit test against a real bounding box, a
 * crosshair positioned as a percentage of a real width, a gradient resolved from a
 * real stylesheet. The unit suite stubs all three, which is exactly why this one
 * exists rather than duplicating it.
 */
import { expect, test } from '@playwright/test'
import type { Locator, Page } from '@playwright/test'

/**
 * Which section each of the four chart plots lives in.
 *
 * Scoped by section rather than by a page-wide index: the gallery also mounts the
 * Jobs panel, which is full of charts, and a global `.nth(2)` would silently start
 * pointing at one of those.
 */
const PLOTS: readonly [string, number][] = [
  ['basic', 0],
  ['synced', 0],
  ['synced', 1],
  ['controlled', 0],
]

/** The plot of the nth chart in the chart gallery, zero-indexed. */
function plot(page: Page, nth: number): Locator {
  const [section, index] = PLOTS[nth]!
  return page.getByTestId(section).locator('.charts-plot-area').nth(index)
}

/**
 * Move the pointer to `fraction` across a plot, vertically centred.
 *
 * Scrolled into view first: `boundingBox()` is viewport-relative and `mouse.move`
 * does not auto-scroll the way `click()` does, so a chart below the fold would be
 * "hovered" at coordinates outside the window and nothing would happen.
 */
async function hover(target: Locator, fraction: number): Promise<void> {
  await target.scrollIntoViewIfNeeded()
  const box = await target.boundingBox()
  if (box === null) {
    throw new Error('the plot has no box — the page did not lay out')
  }
  await target.page().mouse.move(box.x + box.width * fraction, box.y + box.height / 2)
}

/** Press at `from`, move to `to`, release — a drag across one plot. */
async function drag(target: Locator, from: number, to: number): Promise<void> {
  await target.scrollIntoViewIfNeeded()
  const box = await target.boundingBox()
  if (box === null) {
    throw new Error('the plot has no box — the page did not lay out')
  }
  const y = box.y + box.height / 2
  const mouse = target.page().mouse
  await mouse.move(box.x + box.width * from, y)
  await mouse.down()
  await mouse.move(box.x + box.width * to, y, { steps: 8 })
  await mouse.up()
}

test.beforeEach(async ({ page }) => {
  await page.goto('/')
})

test('renders every section, and the stylesheet reached the page', async ({ page }) => {
  await expect(page.getByTestId('basic').locator('svg.charts-svg')).toBeVisible()
  await expect(page.getByTestId('basic').locator('.charts-plot-area')).toHaveCount(1)
  await expect(page.getByTestId('synced').locator('.charts-plot-area')).toHaveCount(2)
  await expect(page.getByTestId('controlled').locator('.charts-plot-area')).toHaveCount(1)
  // The area's fill comes from a gradient the stylesheet defines. A page that
  // loaded the components but not the CSS still renders paths — and looks broken.
  const fill = await page
    .getByTestId('basic')
    .locator('path.charts-area')
    .first()
    .evaluate((el) => getComputedStyle(el).fill)
  expect(fill).toContain('url(')
})

test('every series is coloured, and the fill is a gradient', async ({ page }) => {
  // Two regressions in one assertion.
  //
  // `charts.css` shipped exactly two series names, so any other class got no rule and the area
  // fell through to a black silhouette — which is what these demos were. And the first fix for it
  // set `fill` on `.charts-area`, which beats the presentation attribute carrying the gradient
  // reference and flattened every area into one solid block.
  const area = page.getByTestId('basic').locator('path.charts-area').first()
  expect(await area.evaluate((el) => getComputedStyle(el).fill)).toContain('url(')

  const stops = await page
    .getByTestId('basic')
    .locator('.charts-gradient')
    .first()
    .evaluate((g) => ({
      top: getComputedStyle(g.querySelector('.charts-gradient-top')!).stopOpacity,
      bottom: getComputedStyle(g.querySelector('.charts-gradient-bottom')!).stopOpacity,
    }))
  expect(stops.top, 'a gradient needs two different stops').not.toBe(stops.bottom)

  // And nothing on the page is a black mark.
  const marks = await page.evaluate(() =>
    [...document.querySelectorAll('.charts-legend-dot')].map(
      (d) => getComputedStyle(d).backgroundColor,
    ),
  )
  expect(marks.length).toBeGreaterThan(0)
  for (const colour of marks) {
    expect(colour, 'a legend dot must carry its series colour').not.toBe('rgb(0, 0, 0)')
  }
})

test('a series class the stylesheet has no slot for still draws', async ({ page }) => {
  // The default matters more than the slots: a consumer naming a class the library never heard of
  // is not a broken consumer, and rendering their chart black is a broken default.
  const stop = await page.evaluate(() => {
    const gradient = document.querySelector('[data-testid="basic"] .charts-gradient')!
    gradient.className = 'charts-gradient charts-series-nothing-defines-this'
    return getComputedStyle(gradient.querySelector('.charts-gradient-top')!).stopColor
  })
  expect(stop).not.toBe('rgb(0, 0, 0)')
  expect(stop).not.toBe('rgba(0, 0, 0, 0)')
})

test('Show all is inert until there is something to widen', async ({ page }) => {
  // A control that does nothing when you press it is indistinguishable from a broken one.
  const controlled = page.getByTestId('controlled')
  const showAll = controlled.getByTestId('clear-window')
  await expect(showAll).toBeDisabled()

  await drag(plot(page, 3), 0.25, 0.75)
  await expect(showAll).toBeEnabled()
  await expect(controlled.getByTestId('window-readout')).not.toHaveText('window: full')

  await showAll.click()
  await expect(controlled.getByTestId('window-readout')).toHaveText('window: full')
  await expect(showAll).toBeDisabled()
})

test('a zoomed chart can be moved, not just reset', async ({ page }) => {
  // A chart you can narrow but never move makes you reset and start again to see the next
  // stretch — and eight presses of an arrow is not how anyone reaches an hour away, which is why
  // there is a scrubber as well as steps.
  const basic = page.getByTestId('basic')
  await drag(plot(page, 0), 0.2, 0.45)
  const label = () => basic.locator('.charts-x-tick').first().innerText()
  const zoomed = await label()

  await expect(basic.locator('.charts-zoom-step')).toHaveCount(2)
  await basic.locator('.charts-zoom-step').nth(1).click()
  const later = await label()
  expect(later, 'stepping later must move the window').not.toBe(zoomed)

  await basic.locator('.charts-zoom-step').nth(0).click()
  expect(await label(), 'and stepping back must return to it').toBe(zoomed)

  const scrub = basic.locator('.charts-zoom-scrub')
  await expect(scrub).toBeVisible()
  await scrub.fill(String(Math.floor(Number(await scrub.getAttribute('max')) * 0.8)))
  expect(await label(), 'the scrubber must reach somewhere the steps did not').not.toBe(later)
})

test('the controlled demo gets the same controls, driven by the page', async ({ page }) => {
  const controlled = page.getByTestId('controlled')
  // Nothing to navigate until there is a window.
  await expect(controlled.getByTestId('window-controls')).toHaveCount(0)

  await drag(plot(page, 3), 0.2, 0.5)
  const controls = controlled.getByTestId('window-controls')
  await expect(controls).toBeVisible()
  const before = await controlled.getByTestId('window-readout').innerText()

  await controls.locator('.charts-zoom-step').nth(1).click()
  await expect(controlled.getByTestId('window-readout')).not.toHaveText(before)

  // The page owns the way back, so the control does not offer a second one.
  await expect(controls.locator('.charts-zoom-reset')).toHaveCount(0)
})

test('the empty chart says what happened, with an icon and a suggestion', async ({ page }) => {
  // A bare pair of axes reads as a chart that failed to draw; a bare sentence says less than it
  // could. Icon, title, and what to try instead.
  const empty = page.getByTestId('empty')
  await expect(empty.locator('.charts-empty-title')).toHaveText('Nothing in this window')
  await expect(empty.locator('.charts-empty-hint')).not.toBeEmpty()
  await expect(empty.locator('.charts-empty svg.charts-icon')).toHaveCount(1)
  await expect(empty.locator('svg.charts-svg'), 'and no plot at all').toHaveCount(0)
})

test('hovering draws a crosshair, a dot per series, and the tooltip', async ({ page }) => {
  const basic = page.getByTestId('basic')
  await hover(plot(page, 0), 0.5)
  await expect(basic.locator('.charts-crosshair')).toHaveCount(1)
  await expect(basic.locator('.charts-dot')).toHaveCount(2)
  await expect(basic.getByTestId('tip')).toBeVisible()
})

test('the tooltip flips to the left of the cursor near the right edge', async ({ page }) => {
  const target = plot(page, 0)
  await hover(target, 0.2)
  const near = page.getByTestId('basic').locator('.charts-tooltip')
  expect(await near.evaluate((el) => el.style.left)).not.toBe('')
  await hover(target, 0.9)
  expect(await near.evaluate((el) => el.style.right)).not.toBe('')
})

test('every tooltip names the series, not just the instant', async ({ page }) => {
  // These demos showed a bare `00:24`, or `00:24 · 90` with nothing saying what 90 was. A tooltip
  // that names the time and not the numbers is not doing the one job it has.
  for (const [section, plot] of [
    ['basic', 0],
    ['synced', 0],
    ['synced', 1],
    ['controlled', 0],
  ] as const) {
    const target = page.getByTestId(section).locator('.charts-plot-area').nth(plot)
    await hover(target, 0.4)
    const card = page.getByTestId(section).locator('.charts-tooltip-card').first()
    await expect(card, `${section}[${plot}] must show a card`).toBeVisible()
    await expect(card.locator('.charts-tooltip-label')).toHaveCount(2)
    // Every row carries a value, and the two dots carry their series' own colours rather than the
    // card's text colour.
    for (const value of await card.locator('.charts-tooltip-value').allInnerTexts()) {
      expect(value.trim(), `${section}[${plot}] value`).not.toBe('')
    }
    const dots = await card
      .locator('.charts-tooltip-dot')
      .evaluateAll((els) => els.map((el) => getComputedStyle(el).backgroundColor))
    expect(dots).toHaveLength(2)
    expect(new Set(dots).size, 'two series, two colours').toBe(2)
    await page.mouse.move(2, 2)
  }
})

test('the crosshair leaves with the cursor', async ({ page }) => {
  await hover(plot(page, 0), 0.5)
  await page.mouse.move(5, 5)
  await expect(page.getByTestId('basic').locator('.charts-crosshair')).toHaveCount(0)
})

test('hiding a series through the legend redraws the chart', async ({ page }) => {
  const basic = page.getByTestId('basic')
  await expect(basic.locator('path.charts-area')).toHaveCount(2)
  await basic.locator('.charts-legend-name').first().click()
  await expect(basic.locator('path.charts-area')).toHaveCount(1)
  await expect(basic.locator('.charts-legend-item').first()).toHaveClass(/is-hidden/)
  await basic.locator('.charts-legend-name').first().click()
  await expect(basic.locator('path.charts-area')).toHaveCount(2)
})

test('dragging zooms, and the reset pill puts the range back', async ({ page }) => {
  const basic = page.getByTestId('basic')
  const before = await basic.locator('.charts-x-tick').last().textContent()
  await drag(plot(page, 0), 0.2, 0.6)
  await expect(basic.locator('button.charts-zoom-reset')).toBeVisible()
  await expect(basic.locator('.charts-x-tick').last()).not.toHaveText(before ?? '')
  await basic.locator('button.charts-zoom-reset').click()
  await expect(basic.locator('button.charts-zoom-reset')).toHaveCount(0)
  await expect(basic.locator('.charts-x-tick').last()).toHaveText(before ?? '')
})

test('a shared crosshair moves both charts at once', async ({ page }) => {
  // The reason `sharedIndex()` exists: a plain ref is unwrapped on its way through
  // the template and each chart ends up with a private copy of the number.
  const synced = page.getByTestId('synced')
  await hover(plot(page, 1), 0.4)
  await expect(synced.locator('.charts-crosshair')).toHaveCount(2)
  await expect(synced.getByTestId('tip-top')).toBeVisible()
})

test('a click parks a crosshair that survives the cursor leaving', async ({ page }) => {
  const synced = page.getByTestId('synced')
  await plot(page, 1).click({ position: { x: 200, y: 40 } })
  await page.mouse.move(5, 5)
  await expect(synced.locator('.charts-crosshair-pinned')).toHaveCount(2)
  await expect(synced.getByTestId('pinned-readout')).not.toHaveText('pinned: none')
  await expect(synced.getByTestId('tip-bottom')).toBeVisible()
})

test('Escape drops the pin', async ({ page }) => {
  await plot(page, 1).click({ position: { x: 200, y: 40 } })
  await page.keyboard.press('Escape')
  await expect(page.getByTestId('pinned-readout')).toHaveText('pinned: none')
})

test('clicking the page behind the charts drops the pin', async ({ page }) => {
  await plot(page, 1).click({ position: { x: 200, y: 40 } })
  await page.locator('h1').first().click()
  await expect(page.getByTestId('pinned-readout')).toHaveText('pinned: none')
})

test('a controlled zoom reports its range and slices nothing itself', async ({ page }) => {
  const controlled = page.getByTestId('controlled')
  await expect(controlled.getByTestId('window-readout')).toHaveText('window: full')
  await drag(plot(page, 3), 0.25, 0.75)
  await expect(controlled.getByTestId('window-readout')).not.toHaveText('window: full')
  // The chart never draws its own reset pill in controlled mode — the page owns the
  // window, so the page owns putting it back.
  await expect(controlled.locator('button.charts-zoom-reset')).toHaveCount(0)
  await controlled.getByTestId('clear-window').click()
  await expect(controlled.getByTestId('window-readout')).toHaveText('window: full')
})
