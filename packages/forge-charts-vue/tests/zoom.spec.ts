/**
 * Drag-to-zoom, and moving the window once you have one.
 *
 * Asserted against the same cases as `forge-charts::zoom`'s own tests — two ports agree on the
 * arithmetic or they are not two ports of the same thing.
 */
import { describe, expect, it } from 'vitest'

import type { ZoomRange } from '../src/zoom'
import {
  MIN_ZOOM_SPAN,
  PAN_OVERLAP,
  commitDrag,
  offsetToOriginal,
  panZoom,
  seekZoom,
  zoomIsEmpty,
  zoomLength,
} from '../src/zoom'

/** A window, written the short way. */
const window = (from: number, to: number): ZoomRange => ({ fromIndex: from, toIndex: to })

describe('zoomLength', () => {
  it('counts both ends', () => {
    expect(zoomLength(window(0, 0))).toBe(1)
    expect(zoomLength(window(3, 7))).toBe(5)
  })
})

describe('zoomIsEmpty', () => {
  it('is empty only when the start is past the end', () => {
    expect(zoomIsEmpty(window(4, 3))).toBe(true)
    expect(zoomIsEmpty(window(3, 3))).toBe(false)
    expect(zoomIsEmpty(window(0, 9))).toBe(false)
  })
})

describe('offsetToOriginal', () => {
  it('maps a display index back into the unsliced data', () => {
    expect(offsetToOriginal(window(10, 19), 0)).toBe(10)
    expect(offsetToOriginal(window(10, 19), 5)).toBe(15)
  })
})

describe('commitDrag', () => {
  it('builds a window from the two indices a drag produced', () => {
    expect(commitDrag(2, 6, 20)).toEqual(window(2, 6))
  })

  it('auto-orients, so a right-to-left drag works', () => {
    expect(commitDrag(6, 2, 20)).toEqual(commitDrag(2, 6, 20))
  })

  it('clamps to the data it has', () => {
    expect(commitDrag(5, 99, 20)).toEqual(window(5, 19))
    expect(commitDrag(99, 99, 20)).toBeNull()
  })

  it('refuses a drag too short to be a window', () => {
    // Anything under `MIN_ZOOM_SPAN` is a click, not a zoom — without this a twitch during a
    // click snaps the chart to a single point.
    expect(commitDrag(4, 4, 20)).toBeNull()
    expect(MIN_ZOOM_SPAN).toBe(2)
  })

  it('accepts the shortest window that counts', () => {
    // CONTROL for the case above: exactly `MIN_ZOOM_SPAN` wide is a window.
    expect(commitDrag(4, 5, 20)).toEqual(window(4, 5))
  })

  it('refuses to zoom into nothing', () => {
    expect(commitDrag(0, 5, 0)).toBeNull()
  })
})

describe('panZoom', () => {
  it('slides a window forward, keeping its width', () => {
    const moved = panZoom(window(0, 9), 60, 'later')
    expect(zoomLength(moved!)).toBe(10)
    // Ten wide, two overlapping — so it advances by eight.
    expect(moved).toEqual(window(8, 17))
  })

  it('and backward', () => {
    expect(panZoom(window(20, 29), 60, 'earlier')).toEqual(window(12, 21))
  })

  it('keeps a shared edge, so nothing falls between two views', () => {
    const first = window(10, 19)
    const next = panZoom(first, 60, 'later')!
    expect(next.fromIndex).toBeLessThanOrEqual(first.toIndex)
    expect(PAN_OVERLAP).toBe(2)
  })

  it('stops at the end rather than running past it', () => {
    const moved = panZoom(window(45, 54), 60, 'later')!
    expect(moved.toIndex).toBe(59)
    expect(zoomLength(moved), 'the width is kept even at the boundary').toBe(10)
  })

  it('stops at the start too', () => {
    const moved = panZoom(window(4, 13), 60, 'earlier')!
    expect(moved.fromIndex).toBe(0)
    expect(zoomLength(moved)).toBe(10)
  })

  it('is null when it is already against that end', () => {
    // What lets a caller disable the control instead of offering a press that does nothing.
    expect(panZoom(window(50, 59), 60, 'later')).toBeNull()
    expect(panZoom(window(0, 9), 60, 'earlier')).toBeNull()
  })

  it('always advances, even for a window narrower than the overlap', () => {
    const moved = panZoom(window(0, 1), 60, 'later')!
    expect(moved.fromIndex).toBeGreaterThan(0)
  })

  it('round-trips back to where it started', () => {
    const start = window(20, 29)
    expect(panZoom(panZoom(start, 60, 'later')!, 60, 'earlier')).toEqual(start)
  })
})

describe('seekZoom', () => {
  it('moves the window to a chosen start, keeping its width', () => {
    expect(seekZoom(window(0, 9), 60, 30)).toEqual(window(30, 39))
  })

  it('clamps a start past the end back inside the data', () => {
    // So a caller can hand it a raw slider value without checking it first.
    expect(seekZoom(window(0, 9), 60, 999)).toEqual(window(50, 59))
  })

  it('clamps a negative start', () => {
    expect(seekZoom(window(20, 29), 60, -5)).toEqual(window(0, 9))
  })

  it('rounds a fractional start, which is what a slider gives you', () => {
    expect(seekZoom(window(0, 9), 60, 30.6)).toEqual(window(31, 40))
  })

  it('copes with a window wider than the data', () => {
    expect(seekZoom(window(0, 99), 10, 5)).toEqual(window(0, 9))
  })

  it('copes with no data at all', () => {
    expect(seekZoom(window(0, 9), 0, 3)).toEqual(window(0, 0))
  })
})
