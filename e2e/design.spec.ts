/**
 * Every label has to be readable, and "readable" is a number.
 *
 * The axis ticks measured 4.83:1 at 11px — over the WCAG AA floor of 4.5 and still hard to read,
 * which is not the same thing as legible. A floor scraped is not a target met, so the labels a
 * reader actually has to *decode* — the axis — are held to AAA.
 *
 * Every visible label is swept, on every tab, rather than a list of class names. The list version
 * of this gate passed while a `queue-badge` sat at 4.08:1, because nothing added the badge to the
 * list. A list cannot catch a label nobody remembered to add; a sweep can.
 *
 * Two measurement details, both of which produced false results before they were handled:
 *
 * - Chromium returns two colour syntaxes. `color-mix()` computes to `color(srgb 0.98 0.91 0.91)`
 *   with 0–1 floats; everything else to `rgb()` with 0–255 ints. Reading the floats as ints reports
 *   near-black, and a probe that did so claimed fourteen failures that did not exist.
 * - A translucent background must be composited against *its* background, recursively. The Dead
 *   table tints its section and the badge inside it tinted again; only the stacked result is what a
 *   reader sees.
 */
import { expect, test } from '@playwright/test'
import type { Page } from '@playwright/test'

/** Held to AAA: small text whose exact characters matter. */
const DECODED = ['charts-x-tick', 'charts-y-tick']

/**
 * A disabled control is exempt from WCAG 1.4.3, but not from being legible.
 *
 * Held to 4.5 all the same: at 2.0:1 the pager buttons read as broken rather than inactive, which
 * is the complaint that produced this sweep in the first place.
 */
const DISABLED_FLOOR = 4.5

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 1000 })
  await page.goto('/')
  // Open the collapsed sections so their labels exist to measure.
  for (const head of await page.getByTestId('panel').locator('.queue-perqueue-head').all()) {
    await head.click()
  }
  await expect(page.getByTestId('panel').locator('.charts-x-tick').first()).toBeVisible()
})

/**
 * Every visible label's contrast against what is actually painted behind it.
 *
 * Keyed by class + size, keeping the worst reading of each — the same class can sit on a white card
 * on one tab and a tinted section on another, and only the worse one matters.
 */
async function sweep(page: Page) {
  const seen = new Map<string, { ratio: number; disabled: boolean }>()
  for (const tab of await page.getByTestId('panel').locator('.queue-tab').all()) {
    await tab.click()
    await expect(page.getByTestId('panel').locator('.queue-tab-body')).toBeVisible()
    for (const row of await measure(page)) {
      const prior = seen.get(row.key)
      if (prior === undefined || row.ratio < prior.ratio) {
        seen.set(row.key, { ratio: row.ratio, disabled: row.disabled })
      }
    }
  }
  return seen
}

/** One tab's worth of readings. */
function measure(page: Page) {
  return page.evaluate(() => {
    type Rgba = [number, number, number, number]
    /** Both syntaxes Chromium emits: `rgb()` in 0–255, `color(srgb …)` in 0–1. */
    const parse = (colour: string): Rgba => {
      const n = colour.match(/[\d.]+(e-?\d+)?/g)!.map(Number)
      const scale = colour.startsWith('color(') ? 255 : 1
      return [n[0] * scale, n[1] * scale, n[2] * scale, n.length > 3 ? n[3] : 1]
    }
    const over = (fg: Rgba, bg: Rgba): Rgba =>
      [0, 1, 2].map((i) => fg[i] * fg[3] + bg[i] * (1 - fg[3])).concat(1) as Rgba
    /** Composite every translucent layer, from the first opaque ancestor back up. */
    const background = (el: Element): Rgba => {
      const layers: Rgba[] = []
      for (let node: Element | null = el; node !== null; node = node.parentElement) {
        const colour = getComputedStyle(node).backgroundColor
        if (colour === 'transparent') continue
        const layer = parse(colour)
        if (layer[3] === 0) continue
        layers.push(layer)
        if (layer[3] === 1) break
      }
      return layers.reduceRight((acc, layer) => over(layer, acc), [255, 255, 255, 1] as Rgba)
    }
    const luminance = ([r, g, b]: Rgba) => {
      const channel = (v: number) =>
        v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4
      return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }
    const out: { key: string; ratio: number; disabled: boolean }[] = []
    for (const el of [...document.querySelectorAll('.queue-panel *')]) {
      // Only the element's own text. A container's ratio is its children's, counted twice.
      const own = [...el.childNodes]
        .filter((n) => n.nodeType === Node.TEXT_NODE)
        .map((n) => n.textContent!.trim())
        .join('')
      if (own === '' || (el as HTMLElement).offsetParent === null) continue
      const style = getComputedStyle(el)
      const bg = background(el)
      const fg = over(parse(style.color), bg)
      const [lighter, darker] = [luminance(fg), luminance(bg)].sort((a, b) => b - a)
      const name = (el.className || el.tagName.toLowerCase()).toString().split(' ')[0]
      out.push({
        key: `${name} @${parseFloat(style.fontSize)}px`,
        ratio: (lighter + 0.05) / (darker + 0.05),
        disabled: (el as HTMLButtonElement).disabled === true,
      })
    }
    return out
  })
}

test('the labels a reader decodes clear AAA', async ({ page }) => {
  const seen = await sweep(page)
  const decoded = [...seen].filter(([key]) => DECODED.some((name) => key.startsWith(`${name} @`)))
  expect(decoded.length, 'the axis labels must be present to be measured').toBeGreaterThan(0)
  for (const [key, { ratio }] of decoded) {
    expect(ratio, `${key} contrast`).toBeGreaterThanOrEqual(7)
  }
})

test('every label in the panel clears AA, on every tab', async ({ page }) => {
  const seen = await sweep(page)
  // A sanity floor on the sweep itself: a probe that found nothing would otherwise pass.
  expect(seen.size, 'labels measured').toBeGreaterThan(30)
  const failures = [...seen]
    .filter(([, v]) => v.ratio < (v.disabled ? DISABLED_FLOOR : 4.5))
    .map(([key, v]) => `${key} = ${v.ratio.toFixed(2)}${v.disabled ? ' [disabled]' : ''}`)
  expect(failures).toEqual([])
})

test('the axis labels are not smaller than the supporting copy', async ({ page }) => {
  // Contrast is only half of it: 11px grey was the other half.
  const sizes = await page.evaluate(() =>
    ['charts-x-tick', 'charts-y-tick'].map((name) => {
      const el = document.querySelector(`.${name}`)
      return el === null ? 0 : parseFloat(getComputedStyle(el).fontSize)
    }),
  )
  for (const size of sizes) {
    expect(size).toBeGreaterThanOrEqual(12)
  }
})


test('every control is one of the intended sizes, with an icon not a glyph', async ({ page }) => {
  // Measured before this pass: 26px, 33px and 37px tall, three backgrounds, no focus ring. Two
  // heights on purpose — 30px to *do* something, 24px to *look at* something — is hierarchy; five
  // heights by accident is not.
  const groups = await page.evaluate(() => {
    const heightsOf = (selector: string) =>
      [...document.querySelectorAll(selector)]
        .filter((el) => el.getBoundingClientRect().height > 0)
        .map((el) => Math.round(el.getBoundingClientRect().height))
    return {
      act: heightsOf('.queue-demo-btn, .queue-bulk-btn, .queue-card-pause, .queue-cron-run'),
      look: heightsOf('.charts-period, .queue-subtab'),
      iconOnly: heightsOf('.queue-perqueue-toggle, .queue-chart-expand'),
    }
  })
  for (const [name, heights] of Object.entries(groups)) {
    expect(heights.length, `${name} must have controls to measure`).toBeGreaterThan(0)
    expect(new Set(heights).size, `${name} heights: ${heights.join(',')}`).toBe(1)
  }
})

test('no text glyph is standing in for an icon', async ({ page }) => {
  // ‹ › ▾ ▸ ⤢ × were doing icons' work. A glyph cannot be sized, cannot be centred reliably in a
  // box, and carries a font's idea of its own baseline.
  const glyphs = await page.evaluate(
    () => (document.querySelector('.queue-panel')?.textContent ?? '').match(/[‹›▾▸⤢×]/g)?.length ?? 0,
  )
  expect(glyphs).toBe(0)
  expect(
    await page.locator('.queue-panel svg.charts-icon').count(),
    'and the icons that replaced them are drawn',
  ).toBeGreaterThan(0)
})

test('keyboard focus is visible on the panel controls', async ({ page }) => {
  // An invisible focus state is the accessibility failure the brief names.
  const outline = await page.evaluate(() => {
    const button = document.querySelector('.queue-panel .queue-demo-btn') as HTMLElement
    button.focus()
    const style = getComputedStyle(button)
    return { width: style.outlineWidth, style: style.outlineStyle }
  })
  expect(outline.style).not.toBe('none')
  expect(parseFloat(outline.width)).toBeGreaterThanOrEqual(2)
})
