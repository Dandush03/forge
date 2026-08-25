/**
 * Axis ticks, asserted against the same cases as `forge-charts::axis`.
 */
import { describe, expect, it } from 'vitest'
import { niceYTicks, niceYTicksCapped, padYMax, selectXIndices, Y_HEADROOM } from '../src'

describe('niceYTicks', () => {
  it('picks round numbers for a small max', () => {
    expect(niceYTicks(10)).toEqual([0, 2, 4, 6, 8, 10])
  })

  it('picks round numbers for a medium max', () => {
    expect(niceYTicks(87)).toEqual([0, 20, 40, 60, 80, 100])
  })

  it('gives an all-zero chart a baseline and one line above', () => {
    expect(niceYTicks(0)).toEqual([0, 1])
    expect(niceYTicks(-3)).toEqual([0, 1])
  })

  it('covers a fractional max', () => {
    const ticks = niceYTicks(0.45)
    expect(ticks[0]).toBe(0)
    expect(ticks[ticks.length - 1]).toBeGreaterThanOrEqual(0.45)
  })
})

describe('niceYTicksCapped', () => {
  // The defect this exists for: nine ticks on a near-idle CPU axis, stacked on
  // top of each other, reading "0.1%, 0.1%, 0.1%" after the formatter.
  it('climbs the ladder rather than exceeding the cap', () => {
    const ticks = niceYTicksCapped(0.4, 3)
    expect(ticks.length).toBeLessThanOrEqual(3)
    expect(ticks[0]).toBe(0)
  })

  it('does not overflow the cap on a tiny max', () => {
    const ticks = niceYTicksCapped(0.15, 4)
    expect(ticks.length).toBeLessThanOrEqual(4)
  })

  // CONTROL: the cap must not change a chart that already fits.
  it('matches the uncapped output on a big axis', () => {
    expect(niceYTicksCapped(100, 6)).toEqual([0, 20, 40, 60, 80, 100])
  })

  it('never returns fewer than the two it needs', () => {
    expect(niceYTicksCapped(100, 0).length).toBeGreaterThanOrEqual(2)
  })
})

describe('the 1/2/5 ladder', () => {
  // Each rung, so the step chosen for a given range is pinned rather than
  // whatever the first case happened to exercise.
  it.each([
    [1, [0, 0.2, 0.4, 0.6, 0.8, 1]],
    [3, [0, 1, 2, 3]],
    [6, [0, 2, 4, 6]],
    [9, [0, 2, 4, 6, 8, 10]],
    [1000, [0, 200, 400, 600, 800, 1000]],
  ])('picks a round step for a max of %i', (max, expected) => {
    expect(niceYTicks(max)).toEqual(expected)
  })

  // Climbing: each rung has to be taken, not skipped. These maxima were chosen so
  // that between them the climb starts from a step of 1, 2, 5 and 10 in turn.
  it.each([
    [9, 4],
    [95, 2],
    [0.4, 3],
    [45, 3],
    [450, 4],
    [7, 2],
  ])('climbs to fit a cap of %i for a max of %d', (max, cap) => {
    const ticks = niceYTicksCapped(max, cap)
    expect(ticks.length).toBeLessThanOrEqual(cap)
    expect(ticks[0]).toBe(0)
    expect(ticks[ticks.length - 1]).toBeGreaterThanOrEqual(max)
  })
})

describe('padYMax', () => {
  it('leaves headroom above the data', () => {
    expect(padYMax(100)).toBeCloseTo(110, 9)
    expect(Y_HEADROOM).toBe(1.1)
  })

  // Left alone, so niceYTicks still emits its [0, 1] fallback for empty data.
  it('leaves a non-positive max alone', () => {
    expect(padYMax(0)).toBe(0)
    expect(padYMax(-5)).toBe(-5)
  })
})

describe('selectXIndices', () => {
  it('never leaves the last two labels crowded together', () => {
    // Ten points at a seven-label budget strides by 2, reaching 8, and the old code appended 9
    // beside it — `16:4652` in a mini-chart. The last tick moves out to the end instead.
    expect(selectXIndices(10, 7)).toEqual([0, 2, 4, 6, 9])
  })

  it('keeps every gap within a stride of every other, at any size', () => {
    // The property, not the example: no gap may be less than half of any other. That is what
    // fails on the old algorithm for 31 of the counts between 3 and 200 — every one where the
    // stride leaves a short remainder at the end.
    for (let n = 3; n <= 200; n += 1) {
      const idx = selectXIndices(n, 7)
      const gaps = idx.slice(1).map((v, i) => v - idx[i]!)
      const min = Math.min(...gaps)
      const max = Math.max(...gaps)
      expect(min * 2, `n=${n} gaps ${JSON.stringify(gaps)}`).toBeGreaterThan(max)
    }
  })

  it('keeps both endpoints', () => {
    const out = selectXIndices(30, 6)
    expect(out[0]).toBe(0)
    expect(out[out.length - 1]).toBe(29)
  })

  it('caps the count', () => {
    expect(selectXIndices(30, 6).length).toBeLessThanOrEqual(7)
  })

  it('returns everything when it fits', () => {
    expect(selectXIndices(5, 10)).toEqual([0, 1, 2, 3, 4])
  })

  it('handles the degenerate inputs', () => {
    expect(selectXIndices(0, 6)).toEqual([])
    expect(selectXIndices(1, 6)).toEqual([0])
    expect(selectXIndices(9, 1)).toEqual([0, 8])
  })
})
