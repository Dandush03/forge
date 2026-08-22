/**
 * Zoom and hover, asserted against the same cases as the Rust.
 */
import { describe, expect, it } from 'vitest'
import {
  commitDrag,
  MIN_ZOOM_SPAN,
  offsetToOriginal,
  pixelToIndex,
  zoomIsEmpty,
  zoomLength,
} from '../src'

describe('commitDrag', () => {
  it('keeps a left-to-right drag as drawn', () => {
    const z = commitDrag(2, 5, 10)
    expect(z).toEqual({ fromIndex: 2, toIndex: 5 })
    expect(zoomLength(z!)).toBe(4)
  })

  it('normalises a right-to-left drag', () => {
    expect(commitDrag(5, 2, 10)).toEqual({ fromIndex: 2, toIndex: 5 })
  })

  it('clamps past the last index', () => {
    expect(commitDrag(0, 999, 10)).toEqual({ fromIndex: 0, toIndex: 9 })
  })

  // A twitch during a click must not snap the chart to one point.
  it('rejects a drag too short to mean anything', () => {
    expect(commitDrag(4, 4, 10)).toBeNull()
  })

  // CONTROL for the rejection: the smallest allowed span is accepted.
  it('accepts the minimum span', () => {
    const z = commitDrag(3, 4, 10)
    expect(zoomLength(z!)).toBe(MIN_ZOOM_SPAN)
  })

  it('handles empty data', () => {
    expect(commitDrag(0, 5, 0)).toBeNull()
  })
})

describe('a zoom range', () => {
  it('translates a display index back to the original', () => {
    expect(offsetToOriginal({ fromIndex: 7, toIndex: 12 }, 3)).toBe(10)
  })

  it('knows when it covers nothing', () => {
    expect(zoomIsEmpty({ fromIndex: 5, toIndex: 4 })).toBe(true)
    expect(zoomIsEmpty({ fromIndex: 4, toIndex: 5 })).toBe(false)
  })
})

describe('pixelToIndex', () => {
  it('snaps to the nearest point', () => {
    expect(pixelToIndex(0, 0, 1000, 10)).toBe(0)
    expect(pixelToIndex(1000, 0, 1000, 10)).toBe(9)
    expect(pixelToIndex(500, 0, 1000, 10)).toBe(5)
    expect(pixelToIndex(56, 0, 1000, 10)).toBe(1)
    expect(pixelToIndex(54, 0, 1000, 10)).toBe(0)
  })

  it('clamps a pixel outside the plot to the nearest end', () => {
    expect(pixelToIndex(-500, 0, 1000, 10)).toBe(0)
    expect(pixelToIndex(5000, 0, 1000, 10)).toBe(9)
  })

  it('handles a chart with nothing to hover', () => {
    expect(pixelToIndex(50, 0, 1000, 1)).toBe(0)
    expect(pixelToIndex(50, 0, 0, 10)).toBe(0)
  })
})
