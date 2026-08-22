/**
 * The path strings, compared against `forge-charts::path`'s own assertions.
 *
 * Whole strings, not shapes. Two charts are homologous when they emit the same
 * `d` attribute for the same data — anything looser would let the two drift into
 * drawing similar pictures with different geometry.
 */
import { describe, expect, it } from 'vitest'
import { areaPath, linePath } from '../src'

describe('areaPath', () => {
  it('closes back to the baseline', () => {
    const p = areaPath([1, 2, 1], 2, 100, 50)
    expect(p.endsWith(' L 100.00,50.00 L 0.00,50.00 Z')).toBe(true)
    expect(p.startsWith('M 0.00,')).toBe(true)
  })

  it('is empty for no data', () => {
    expect(areaPath([], 1, 100, 50)).toBe('')
  })

  // The whole string, so the geometry is pinned rather than sampled.
  it('emits the exact path the Rust emits', () => {
    expect(areaPath([0, 5, 10], 10, 200, 100)).toBe(
      'M 0.00,100.00 L 100.00,50.00 L 200.00,0.00 L 200.00,100.00 L 0.00,100.00 Z',
    )
  })
})

describe('linePath', () => {
  it('visits every point without closing', () => {
    const p = linePath([0, 5, 10], 10, 200, 100)
    expect(p).not.toContain('Z')
    expect(p.startsWith('M 0.00,100.00')).toBe(true)
    expect(p.endsWith('L 200.00,0.00')).toBe(true)
  })

  it('renders a lone point as a move only', () => {
    const p = linePath([5], 10, 200, 100)
    expect(p.startsWith('M')).toBe(true)
    expect(p).not.toContain(' L')
  })

  it('is empty for no data', () => {
    expect(linePath([], 1, 100, 50)).toBe('')
  })
})
