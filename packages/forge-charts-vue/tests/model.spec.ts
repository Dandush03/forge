/**
 * The render model, against the Rust's own cases.
 *
 * Every assertion here has a counterpart in `forge-charts::chart`'s test module —
 * these are the same inputs and the same expected numbers, because homologation
 * means the two ports agree on the arithmetic, not merely on the API shape.
 */
import { describe, expect, it } from 'vitest'

import { buildModel, filterHidden, formatYTick, sliceModel } from '../src/model'
import { areaSeries } from '../src/series'

const A = areaSeries('A', 'a')
const B = areaSeries('B', 'b')

/** Two series over three rows. */
function rows(): [number, number][] {
  return [
    [1, 4],
    [2, 5],
    [3, 6],
  ]
}

const label = (d: [number, number]) => String(d[0])
const values = (d: [number, number]) => [d[0], d[1]]

describe('buildModel', () => {
  it('aligns each series with its slot in yValues', () => {
    const m = buildModel(rows(), label, values, [A, B])
    expect(m.labels).toEqual(['1', '2', '3'])
    expect(m.series[0]!.values).toEqual([1, 2, 3])
    expect(m.series[1]!.values).toEqual([4, 5, 6])
    expect(m.yMax).toBe(6)
    expect(m.empty).toBe(false)
  })

  it('marks empty data empty, with a zero max', () => {
    const m = buildModel([], label, values, [A])
    expect(m.empty).toBe(true)
    expect(m.yMax).toBe(0)
    expect(m.labels).toEqual([])
  })

  it('marks data with no declared series empty', () => {
    const m = buildModel(rows(), label, values, [])
    expect(m.empty).toBe(true)
  })

  it('zero-fills a series the row did not supply', () => {
    const m = buildModel([[1, 4]] as [number, number][], label, (d) => [d[0]], [A, B])
    expect(m.series[0]!.values).toEqual([1])
    expect(m.series[1]!.values, 'a declared series must still be drawn').toEqual([0])
  })
})

describe('filterHidden', () => {
  it('returns the model untouched when nothing is hidden', () => {
    const m = buildModel(rows(), label, values, [A, B])
    expect(filterHidden(m, new Set())).toBe(m)
  })

  it('drops the hidden series and rescales the axis to the survivors', () => {
    const m = filterHidden(buildModel(rows(), label, values, [A, B]), new Set(['b']))
    expect(m.series.map((s) => s.colorClass)).toEqual(['a'])
    expect(m.yMax, 'the axis must fit what is actually drawn').toBe(3)
  })

  it('hiding everything keeps the plot, rather than showing the no-data placeholder', () => {
    const m = filterHidden(buildModel(rows(), label, values, [A, B]), new Set(['a', 'b']))
    expect(m.series).toEqual([])
    expect(m.yMax).toBe(0)
    expect(m.empty, '"you turned it off" is not "nothing arrived"').toBe(false)
  })
})

describe('sliceModel', () => {
  it('returns the model unchanged when there is no zoom', () => {
    const m = buildModel(rows(), label, values, [A, B])
    expect(sliceModel(m, null)).toBe(m)
  })

  it('trims to the window and recomputes the max inside it', () => {
    const m = sliceModel(buildModel(rows(), label, values, [A, B]), { fromIndex: 0, toIndex: 1 })
    expect(m.labels).toEqual(['1', '2'])
    expect(m.series[0]!.values).toEqual([1, 2])
    expect(m.yMax, 'a zoom rescales both axes').toBe(5)
  })

  it('clamps a window running past the end', () => {
    const m = sliceModel(buildModel(rows(), label, values, [A]), { fromIndex: 2, toIndex: 99 })
    expect(m.labels).toEqual(['3'])
  })

  it('leaves the data alone when the window starts past the end', () => {
    const m = buildModel(rows(), label, values, [A])
    expect(sliceModel(m, { fromIndex: 9, toIndex: 12 }).labels).toEqual(['1', '2', '3'])
  })

  it('leaves an empty model alone', () => {
    const m = buildModel([], label, values, [A])
    expect(sliceModel(m, { fromIndex: 0, toIndex: 1 }).empty).toBe(true)
  })

  it('reverses nothing: a window whose start is past its end collapses to the end', () => {
    const m = sliceModel(buildModel(rows(), label, values, [A]), { fromIndex: 2, toIndex: 1 })
    expect(m.labels).toEqual(['2'])
  })
})

describe('formatYTick', () => {
  it('drops the fraction for whole numbers', () => {
    expect(formatYTick(0)).toBe('0')
    expect(formatYTick(20)).toBe('20')
    expect(formatYTick(100)).toBe('100')
  })

  it('shows one decimal for fractional ticks', () => {
    expect(formatYTick(0.5)).toBe('0.5')
  })
})
