/**
 * The chart body's geometry.
 *
 * The style strings are asserted whole rather than by substring: a tooltip that is
 * 14 pixels off, or a tick anchored the wrong way, is a visual bug no structural
 * assertion would catch.
 */
import { describe, expect, it } from 'vitest'

import {
  MAX_X_LABELS,
  TOOLTIP_FLIP_FRACTION,
  VIEW_H,
  VIEW_W,
  bodyLayout,
  crosshairStyle,
  dotStyle,
  dotsAt,
  pinnedTooltipStyle,
  tooltipStyle,
  labelBudget,
  longestLabel,
  xTickStyle,
  xTicksFor,
  yTickStyle,
  zoomBand,
} from '../src/layout'
import type { RenderModel } from '../src/model'
import { buildModel } from '../src/model'
import { areaSeries } from '../src/series'

/** A model over `values`, one series. */
function model(values: number[]): RenderModel {
  return buildModel(
    values.map((v, i) => ({ v, i })),
    (r) => `t${r.i}`,
    (r) => [r.v],
    [areaSeries('A', 'a')],
  )
}

describe('bodyLayout', () => {
  it('pins yMax to the topmost tick, not to the padded data max', () => {
    // 200 pads to 220; a 4-tick cap climbs the ladder to a 300 top tick. Scaling by
    // 220 would map that tick to a negative y and put its label above the plot.
    const layout = bodyLayout(model([200]), null, 160)
    const top = layout.yGrid.map((t) => t.y).reduce((a, b) => Math.min(a, b))
    expect(layout.yMax).toBeGreaterThanOrEqual(220)
    expect(top).toBeGreaterThanOrEqual(0)
  })

  it('caps tick count by height, so a mini chart does not stack labels', () => {
    expect(bodyLayout(model([100]), null, 80).yGrid.length).toBeLessThanOrEqual(3)
    expect(bodyLayout(model([100]), null, 400).yGrid.length).toBeLessThanOrEqual(6)
  })

  it('labels the y axis through the supplied formatter', () => {
    const layout = bodyLayout(model([10]), (v) => `${v}ms`, 320)
    expect(layout.yGrid.every((t) => t.label.endsWith('ms'))).toBe(true)
  })

  it('falls back to plain numbers with no formatter', () => {
    expect(bodyLayout(model([10]), null, 320).yGrid[0]!.label).toBe('0')
  })

  it('carries every label, and leaves the thinning to whoever measured the plot', () => {
    const layout = bodyLayout(model(Array.from({ length: 40 }, (_, i) => i)), null, 320)
    expect(layout.labels).toHaveLength(40)
    expect(layout.labels[0]).toBe('t0')
  })

  it('draws one area and one line per series', () => {
    const layout = bodyLayout(model([1, 2, 3]), null, 320)
    expect(layout.seriesPaths).toHaveLength(1)
    expect(layout.seriesPaths[0]!.areaD.endsWith(' Z')).toBe(true)
    expect(layout.seriesPaths[0]!.lineD.endsWith(' Z')).toBe(false)
  })

  it('reports the viewBox and the point count', () => {
    const layout = bodyLayout(model([1, 2]), null, 320)
    expect(layout.viewBox).toBe(`0 0 ${VIEW_W} ${VIEW_H}`)
    expect(layout.nPoints).toBe(2)
  })

  it('survives an empty model, so the caller may lay one out before checking', () => {
    const layout = bodyLayout(model([]), null, 320)
    expect(layout.nPoints).toBe(0)
    expect(layout.seriesPaths).toEqual([])
  })

  it('has no labels for a model with none', () => {
    const sparse: RenderModel = { labels: [], series: [], yMax: 10, empty: false }
    expect(bodyLayout(sparse, null, 320).labels).toEqual([])
    expect(xTicksFor([], 7)).toEqual([])
  })
})

describe('labelBudget', () => {
  it('fits the labels to the width it was given', () => {
    expect(labelBudget(800)).toBe(7)
    expect(labelBudget(290)).toBe(5)
    // A Fold-class cover screen, minus the console's padding and the y gutter.
    expect(labelBudget(248)).toBe(4)
  })

  it('fits fewer of a longer label', () => {
    // `Aug 15, 13:00` is two and a half times the width of `13:45`, and the same plot fits far
    // fewer of them — a budget in whole labels overlapped them.
    // At 800px both hit the cap of seven, so the difference shows on a narrower plot.
    expect(labelBudget(500, 13)).toBeLessThan(labelBudget(500, 5))
    expect(labelBudget(290, 13)).toBe(2)
  })

  it('treats a zero-length label as one character rather than dividing by nothing', () => {
    expect(labelBudget(800, 0)).toBe(MAX_X_LABELS)
  })

  it('never drops below naming both ends', () => {
    expect(labelBudget(0)).toBe(2)
    expect(labelBudget(10)).toBe(2)
  })

  it('never exceeds the cap, however wide the screen', () => {
    expect(labelBudget(4000)).toBe(MAX_X_LABELS)
  })
})

describe('longestLabel', () => {
  it('measures the widest label in the set', () => {
    expect(longestLabel(['13:45', 'Aug 15, 13:00'])).toBe(13)
    expect(longestLabel([])).toBe(0)
  })
})

describe('xTicksFor', () => {
  const labels = Array.from({ length: 40 }, (_, i) => `t${i}`)

  it('draws at most the budget, and always both ends', () => {
    const ticks = xTicksFor(labels, 3)
    expect(ticks.length).toBeLessThanOrEqual(4)
    expect(ticks[0]!.label).toBe('t0')
    expect(ticks.at(-1)!.label).toBe('t39')
  })

  it('draws more when there is room for more', () => {
    expect(xTicksFor(labels, 7).length).toBeGreaterThan(xTicksFor(labels, 3).length)
  })

  it('pairs every tick with the label it was cut from', () => {
    for (const tick of xTicksFor(labels, 4)) {
      const index = labels.indexOf(tick.label)
      expect(tick.x).toBeCloseTo((index / (labels.length - 1)) * VIEW_W)
    }
  })
})

describe('yTickStyle', () => {
  const grid = [
    { y: 0, label: 'top' },
    { y: 140, label: 'mid' },
    { y: 280, label: 'bottom' },
  ]

  it('anchors the top label inward so it does not reach the legend', () => {
    expect(yTickStyle(0, grid)).toBe('top: 0.00%; transform: translateY(0);')
  })

  it('anchors the bottom label inward so it does not dip into the x axis', () => {
    expect(yTickStyle(280, grid)).toBe('top: 100.00%; transform: translateY(-100%);')
  })

  it('centres everything in between on its gridline', () => {
    expect(yTickStyle(140, grid)).toBe('top: 50.00%; transform: translateY(-50%);')
  })
})

describe('xTickStyle', () => {
  it('pins the rightmost label to the edge', () => {
    expect(xTickStyle(VIEW_W)).toBe('right: 0; left: auto; transform: none;')
  })

  it('pins the leftmost label to the edge', () => {
    expect(xTickStyle(0)).toBe('left: 0; transform: none;')
  })

  it('centres the rest', () => {
    expect(xTickStyle(VIEW_W / 2)).toBe('left: 50.00%;')
  })
})

describe('dots and crosshairs', () => {
  it('places one dot per series at the index', () => {
    const layout = bodyLayout(model([10, 20, 30]), null, 320)
    const dots = dotsAt(1, layout.series, layout.yMax, layout.nPoints)
    expect(dots).toHaveLength(1)
    expect(dots[0]!.colorClass).toBe('a')
    expect(dots[0]!.x).toBeCloseTo(VIEW_W / 2)
  })

  it('reads a series shorter than the index as zero, on the baseline', () => {
    const dots = dotsAt(5, [{ name: 'A', colorClass: 'a', values: [1] }], 10, 6)
    expect(dots[0]!.y).toBe(VIEW_H)
  })

  it('positions a dot in percent of the plot box', () => {
    expect(dotStyle({ x: 400, y: 140, colorClass: 'a' })).toBe('left: 50.00%; top: 50.00%;')
  })

  it('positions a crosshair to three decimals', () => {
    expect(crosshairStyle(400)).toBe('left: 50.000%;')
  })
})

describe('zoomBand', () => {
  it('spans the drag', () => {
    const band = zoomBand(0, 4, 5)
    expect(band).not.toBeNull()
    expect(band?.x).toBe(0)
    expect(band?.width).toBeCloseTo(VIEW_W)
  })

  it('is the same band whichever direction the drag went', () => {
    expect(zoomBand(4, 0, 5)).toEqual(zoomBand(0, 4, 5))
  })

  it('suppresses a zero-width drag, so a stray click flashes nothing', () => {
    expect(zoomBand(2, 2, 5)).toBeNull()
  })
})

describe('tooltipStyle', () => {
  const rect = { left: 100, top: 50, width: 400, height: 200 }

  it('sits to the right of the cursor in the left of the plot', () => {
    expect(tooltipStyle(rect, 200, 100)).toBe('left: 114.00px; top: 50.00px;')
  })

  it('flips to the cursor’s left past the flip fraction', () => {
    const x = rect.left + rect.width * (TOOLTIP_FLIP_FRACTION + 0.1)
    expect(tooltipStyle(rect, x, 100)).toMatch(/^right: /)
  })

  it('keeps the card inside the plot vertically', () => {
    expect(tooltipStyle(rect, 200, 0)).toBe('left: 114.00px; top: 8.00px;')
    expect(tooltipStyle(rect, 200, 9999)).toBe('left: 114.00px; top: 192.00px;')
  })

  it('treats a zero-width plot as the left edge rather than dividing by it', () => {
    expect(tooltipStyle({ ...rect, width: 0 }, 200, 100)).toMatch(/^left: /)
  })
})

describe('pinnedTooltipStyle', () => {
  it('anchors from the left for a point in the left of the plot', () => {
    expect(pinnedTooltipStyle(0, 10)).toBe('left: calc(0.00% + 14px); top: 6px;')
  })

  it('anchors from the right for a point past the flip fraction', () => {
    expect(pinnedTooltipStyle(9, 10)).toBe('right: calc(0.00% + 14px); top: 6px;')
  })

  it('anchors a single-point chart at the left, having no span to divide by', () => {
    expect(pinnedTooltipStyle(0, 1)).toBe('left: calc(0.00% + 14px); top: 6px;')
  })
})
