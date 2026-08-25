/**
 * Merging per-host series into overlay rows.
 *
 * The zero-fill case is ported straight from the Rust's own test, including its
 * deliberately reversed order — `vals` must follow the worker order, not the order
 * the series happened to arrive in.
 */
import { describe, expect, it } from 'vitest'

import type { HostSeries } from '../src/panel/overlay'
import { displayName, mergeOverlay, pctValue, workerClass, workerOrder } from '../src/panel/overlay'

interface Bucket {
  at: string
  v: number
}

const at = (secs: number) => new Date(secs * 1000).toISOString()

describe('workerClass', () => {
  it('gives each of the first six workers its own colour', () => {
    const first = Array.from({ length: 6 }, (_, i) => workerClass(i))
    expect(new Set(first).size).toBe(6)
  })

  it('wraps past the palette rather than running out', () => {
    expect(workerClass(6)).toBe(workerClass(0))
    expect(workerClass(13)).toBe(workerClass(1))
  })
})

describe('displayName', () => {
  it('prefers the composed pod name', () => {
    expect(displayName({ host: 'h1', name: 'api-worker-3', buckets: [] })).toBe('api-worker-3')
  })

  it('falls back to the host id when the pod set no prefix', () => {
    expect(displayName({ host: 'h1', name: null, buckets: [] })).toBe('h1')
  })
})

describe('workerOrder', () => {
  it('sorts by name so a worker keeps its colour across polls', () => {
    const order = workerOrder([
      { host: 'h2', name: 'b', buckets: [] },
      { host: 'h1', name: 'a', buckets: [] },
    ])
    expect(order.map((w) => w.name)).toEqual(['a', 'b'])
  })

  it('breaks a name tie on the host, so the order is total', () => {
    const order = workerOrder([
      { host: 'h2', name: null, buckets: [] },
      { host: 'h1', name: null, buckets: [] },
    ])
    expect(order.map((w) => w.host)).toEqual(['h1', 'h2'])
  })
})

describe('mergeOverlay', () => {
  const series: HostSeries<Bucket>[] = [
    { host: 'h1', name: 'a', buckets: [{ at: at(60), v: 1 }, { at: at(120), v: 2 }] },
    // h2 is missing the second bucket.
    { host: 'h2', name: 'b', buckets: [{ at: at(60), v: 10 }] },
  ]

  it('follows the worker order, not the series order, and zero-fills a gap', () => {
    // Deliberately h2 first, the opposite of the series slice.
    const order = [
      { host: 'h2', name: 'b' },
      { host: 'h1', name: 'a' },
    ]
    const rows = mergeOverlay(series, order, (b) => b.at, (b) => b.v)
    expect(rows).toHaveLength(2)
    expect(rows[0]!.at).toBe(at(60))
    expect(rows[0]!.vals).toEqual([10, 1])
    expect(rows[1]!.at).toBe(at(120))
    expect(rows[1]!.vals, 'a missing bucket must stay index-aligned').toEqual([0, 2])
  })

  it('is empty when nothing reported', () => {
    expect(mergeOverlay([], [], (b: Bucket) => b.at, (b) => b.v)).toEqual([])
  })

  it('reads zero for a worker that reported nothing at all', () => {
    const rows = mergeOverlay(series, [{ host: 'gone', name: 'ghost' }], (b) => b.at, (b) => b.v)
    expect(rows.map((r) => r.vals)).toEqual([[0], [0]])
  })
})

describe('pctValue', () => {
  it('renders a percentage to one decimal', () => {
    expect(pctValue(12.34)).toBe('12.3%')
  })
})
