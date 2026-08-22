/**
 * The scale math, asserted against the same cases as `forge-charts::scale`.
 *
 * Same inputs, same expectations: two implementations of one chart are only
 * homologous if they agree on the arithmetic, and this is where that is checked.
 */
import { describe, expect, it } from 'vitest'
import { indexToX, valueToY, yToValue } from '../src'

describe('valueToY', () => {
  it('inverts at the endpoints', () => {
    expect(valueToY(0, 10, 200)).toBe(200)
    expect(valueToY(10, 10, 200)).toBe(0)
    expect(valueToY(5, 10, 200)).toBe(100)
  })

  // No data still draws a flat baseline rather than a row of NaN.
  it('handles a zero maximum', () => {
    expect(valueToY(0, 0, 200)).toBe(200)
    expect(Number.isNaN(valueToY(1, 0, 200))).toBe(false)
  })

  it('clamps a negative value to the baseline', () => {
    expect(valueToY(-5, 10, 200)).toBe(200)
  })
})

describe('yToValue', () => {
  it('round-trips through valueToY', () => {
    expect(yToValue(valueToY(7.5, 10, 200), 10, 200)).toBeCloseTo(7.5, 9)
  })

  it('survives a zero height', () => {
    expect(Number.isNaN(yToValue(0, 10, 0))).toBe(false)
  })

  it('survives a zero maximum', () => {
    expect(yToValue(0, 0, 200)).toBe(1)
  })
})

describe('indexToX', () => {
  it('spans zero to the full width', () => {
    expect(indexToX(0, 5, 100)).toBe(0)
    expect(indexToX(4, 5, 100)).toBe(100)
    expect(indexToX(2, 5, 100)).toBe(50)
  })

  it('puts a lone point at the left edge', () => {
    expect(indexToX(0, 1, 100)).toBe(0)
  })
})
