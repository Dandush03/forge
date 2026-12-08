/**
 * The timeline's window arithmetic.
 *
 * `now` is injected, so every assertion here is a fixed answer rather than one
 * that drifts with the clock — which is the reason the module takes it as a
 * parameter in the first place.
 */
import { describe, expect, it } from 'vitest'

import type { TimelineBucket } from '../src/api/generated'
import {
  DEFAULT_PRESET_IDX,
  PRESETS,
  composeZoom,
  minuteResolution,
  resolveSpec,
  totals,
} from '../src/panel/timeline'

const NOW = Date.parse('2026-08-22T12:00:00.000Z')

/** A bucket with only the fields these tests read. */
function bucket(at: string, counts: Partial<TimelineBucket> = {}): TimelineBucket {
  return {
    at,
    enqueued: 0,
    started: 0,
    retried: 0,
    completed: 0,
    failed: 0,
    processing_p50_ms: 0,
    processing_p95_ms: 0,
    processing_p99_ms: 0,
    total_p50_ms: 0,
    total_p95_ms: 0,
    total_p99_ms: 0,
    aggregate_minute_resolution: false,
    ...counts,
  }
}

describe('resolveSpec', () => {
  it('turns a preset into a window ending now', () => {
    const window = resolveSpec({ kind: 'preset', index: DEFAULT_PRESET_IDX }, NOW)
    expect(window.to).toBe('2026-08-22T12:00:00.000Z')
    expect(window.from).toBe('2026-08-22T11:00:00.000Z')
    expect(window.bucketSecs).toBe(60)
  })

  it('picks a finer bucket for a shorter preset', () => {
    expect(resolveSpec({ kind: 'preset', index: 0 }, NOW).bucketSecs).toBe(5)
  })

  it('passes a pinned window through untouched', () => {
    const pinned = {
      kind: 'pinned' as const,
      from: '2026-08-22T11:30:00.000Z',
      to: '2026-08-22T11:35:00.000Z',
      bucketSecs: 5,
    }
    expect(resolveSpec(pinned, NOW)).toEqual({
      from: pinned.from,
      to: pinned.to,
      bucketSecs: 5,
    })
  })

  it('falls back to the default rather than throwing on a bad index', () => {
    // The index comes from a button list. A panel that blanks because a host passed
    // a stale number is worse than one showing the default hour.
    const window = resolveSpec({ kind: 'preset', index: 99 }, NOW)
    expect(window.from).toBe(resolveSpec({ kind: 'preset', index: DEFAULT_PRESET_IDX }, NOW).from)
  })

  it('covers every preset the header offers', () => {
    for (const [index, preset] of PRESETS.entries()) {
      const window = resolveSpec({ kind: 'preset', index }, NOW)
      const span = (Date.parse(window.to) - Date.parse(window.from)) / 1000
      expect(span, preset.label).toBe(preset.secs)
    }
  })
})

describe('composeZoom', () => {
  const buckets = [
    bucket('2026-08-22T11:00:00.000Z'),
    bucket('2026-08-22T11:01:00.000Z'),
    bucket('2026-08-22T11:02:00.000Z'),
  ]

  it('includes the end bucket whole', () => {
    // Its `at` anchors its *start*, so a window ending there drops the point the
    // operator dragged to.
    const pin = composeZoom(buckets, 0, 1, 60)
    expect(pin?.from).toBe('2026-08-22T11:00:00.000Z')
    expect(pin?.to).toBe('2026-08-22T11:02:00.000Z')
  })

  it('picks a finer bucket for the narrower span', () => {
    expect(composeZoom(buckets, 0, 1, 60)?.bucketSecs).toBe(5)
  })

  it('is null when the drag names a bucket that is not there', () => {
    expect(composeZoom(buckets, 0, 9, 60)).toBeNull()
    expect(composeZoom(buckets, 9, 0, 60)).toBeNull()
    expect(composeZoom([], 0, 0, 60)).toBeNull()
  })
})

describe('totals', () => {
  it('adds up the window', () => {
    expect(
      totals([
        bucket('a', { enqueued: 3, retried: 1, completed: 2, failed: 1 }),
        bucket('b', { enqueued: 4, retried: 0, completed: 5, failed: 0 }),
      ]),
    ).toEqual({ enqueued: 7, retried: 1, completed: 7, failed: 1 })
  })

  it('is all zeroes for an empty window', () => {
    expect(totals([])).toEqual({ enqueued: 0, retried: 0, completed: 0, failed: 0 })
  })
})

describe('minuteResolution', () => {
  it('is set when any bucket folds in per-minute aggregates', () => {
    expect(minuteResolution([bucket('a'), bucket('b', { aggregate_minute_resolution: true })])).toBe(
      true,
    )
    expect(minuteResolution([bucket('a')])).toBe(false)
    expect(minuteResolution([])).toBe(false)
  })

  it('reads an older server, which omits the flag, as not set', () => {
    const old = { ...bucket('a') } as Partial<TimelineBucket>
    delete old.aggregate_minute_resolution
    expect(minuteResolution([old as TimelineBucket])).toBe(false)
  })
})
