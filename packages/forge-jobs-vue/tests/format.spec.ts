/**
 * The panel's formatters, against the Rust's own cases.
 *
 * `formatBytes` and `formatMs` assert the exact strings `forge-jobs-ui`'s tests
 * assert — homologation means the two panels put the same words on screen, not
 * merely similar ones.
 *
 * The date-dependent helpers take `now` as a parameter, so these are fixed
 * assertions rather than ones that drift with the clock.
 */
import { describe, expect, it } from 'vitest'

import {
  absoluteMinute,
  agoLabel,
  bucketLabel,
  firesIn,
  formatBucketSize,
  formatBytes,
  formatCount,
  formatMs,
  formatPercent,
  pickBucketSecs,
  secondsSince,
} from '../src/panel/format'

const KB = 1024

describe('formatBytes', () => {
  it('scales through the binary units', () => {
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(KB)).toBe('1.0 KB')
    expect(formatBytes(1536)).toBe('1.5 KB')
    expect(formatBytes(5 * KB * KB)).toBe('5.0 MB')
    expect(formatBytes(2 * KB * KB * KB)).toBe('2.0 GB')
    expect(formatBytes(0)).toBe('0 B')
  })

  it('stops at the largest unit rather than inventing one', () => {
    expect(formatBytes(4 * KB ** 5)).toBe('4.0 PB')
    expect(formatBytes(4096 * KB ** 5)).toBe('4096.0 PB')
  })

  it('reads a negative as zero', () => {
    expect(formatBytes(-5)).toBe('0 B')
  })
})

describe('formatPercent', () => {
  it('uses whole percent at or above one', () => {
    expect(formatPercent(1)).toBe('1%')
    expect(formatPercent(87.4)).toBe('87%')
  })

  it('keeps a decimal below one, so a near-idle axis is not all zeroes', () => {
    expect(formatPercent(0.4)).toBe('0.4%')
  })

  it('says plain zero for zero', () => {
    expect(formatPercent(0)).toBe('0%')
  })
})

describe('formatCount', () => {
  it('rounds to a whole number', () => {
    expect(formatCount(3.6)).toBe('4')
    expect(formatCount(0)).toBe('0')
  })
})

describe('formatMs', () => {
  it('says zero plainly', () => {
    expect(formatMs(0)).toBe('0ms')
  })

  it('shows the two most significant units and no more', () => {
    expect(formatMs(850)).toBe('850ms')
    expect(formatMs(1500)).toBe('1s 500ms')
    expect(formatMs(9_960_000)).toBe('2h 46m')
  })

  it('reaches weeks and months on the long tail', () => {
    expect(formatMs(8 * 24 * 60 * 60 * 1000)).toBe('1w 1d')
    expect(formatMs(31 * 24 * 60 * 60 * 1000)).toBe('1mo 1d')
  })

  it('drops a unit that is zero rather than printing it', () => {
    expect(formatMs(2 * 60 * 60 * 1000)).toBe('2h')
  })

  it('treats a negative as zero', () => {
    expect(formatMs(-5)).toBe('0ms')
  })
})

describe('formatBucketSize', () => {
  it('names whole days, hours and minutes', () => {
    expect(formatBucketSize(86400)).toBe('1d')
    expect(formatBucketSize(3600)).toBe('1h')
    expect(formatBucketSize(60)).toBe('1m')
    expect(formatBucketSize(300)).toBe('5m')
  })

  it('falls back to raw seconds for a size that divides nothing', () => {
    expect(formatBucketSize(90)).toBe('90s')
    expect(formatBucketSize(5)).toBe('5s')
  })
})

describe('pickBucketSecs', () => {
  it('keeps a five-minute span under a hundred buckets', () => {
    expect(pickBucketSecs(5 * 60)).toBe(5)
  })

  it('picks minute buckets for an hour', () => {
    expect(pickBucketSecs(60 * 60)).toBe(60)
  })

  it('falls back to daily on an absurd span', () => {
    expect(pickBucketSecs(365 * 86400)).toBe(86400)
  })

  it('treats a negative span as nothing', () => {
    expect(pickBucketSecs(-10)).toBe(1)
  })
})

describe('bucketLabel', () => {
  const at = '2026-08-22T14:32:07Z'

  it('includes seconds at second granularity', () => {
    expect(bucketLabel(at, 5).split(':')).toHaveLength(3)
  })

  it('drops them at minute granularity', () => {
    expect(bucketLabel(at, 60).split(':')).toHaveLength(2)
  })

  it('names the day at day granularity', () => {
    expect(bucketLabel(at, 86400)).not.toContain(':')
  })
})

describe('secondsSince and agoLabel', () => {
  const now = Date.parse('2026-08-22T14:32:07Z')

  it('counts whole seconds back', () => {
    expect(secondsSince('2026-08-22T14:31:55Z', now)).toBe(12)
    expect(agoLabel('2026-08-22T14:31:55Z', now)).toBe('12s ago')
  })

  it('never goes negative — a clock skewed forward is not a future heartbeat', () => {
    expect(secondsSince('2026-08-22T14:33:00Z', now)).toBe(0)
  })
})

describe('firesIn', () => {
  const now = Date.parse('2026-08-22T12:00:00Z')
  const at = (secs: number) => new Date(now + secs * 1000).toISOString()

  it('counts down in the largest unit that fits', () => {
    expect(firesIn(at(45), now)).toBe('in 45s')
    expect(firesIn(at(600), now)).toBe('in 10m')
    expect(firesIn(at(3 * 3600), now)).toBe('in 3h')
    expect(firesIn(at(2 * 86400 + 4 * 3600), now)).toBe('in 2d 4h')
  })

  it('drops the hours when a day-scale wait lands on a whole day', () => {
    expect(firesIn(at(2 * 86400), now)).toBe('in 2d')
  })

  it('says "any moment now" for something already due', () => {
    expect(firesIn(at(0), now)).toBe('any moment now')
    expect(firesIn(at(-30), now)).toBe('any moment now')
  })
})

describe('absoluteMinute', () => {
  it('pads every field to a fixed width', () => {
    // A local timestamp, so the assertion does not depend on the runner's zone.
    expect(absoluteMinute('2026-01-05T09:07:00')).toBe('2026-01-05 09:07')
  })
})

describe('bucketLabel over a long span', () => {
  const at = '2026-08-22T17:00:00Z'

  it('names the day when the series crosses several', () => {
    // A week at six-hour buckets was labelled `13:00 17:00 21:00 01:00 …` — a wall clock repeating
    // every day, so two ticks four days apart read identically.
    const week = bucketLabel(at, 6 * 60 * 60, 7 * 24 * 60 * 60)
    expect(week).toMatch(/\d/)
    expect(week, 'a bare time is ambiguous over a week').not.toBe(bucketLabel(at, 6 * 60 * 60))
  })

  it('leaves a single day alone', () => {
    // Inside one day a wall clock names one instant, and a date on every tick is noise.
    expect(bucketLabel(at, 3600, 24 * 60 * 60)).toBe(bucketLabel(at, 3600))
  })

  it('still prefers a weekday once the buckets are days', () => {
    expect(bucketLabel(at, 86400, 7 * 24 * 60 * 60)).not.toContain(':')
  })

  it('two ticks days apart read differently', () => {
    const span = 7 * 24 * 60 * 60
    const monday = bucketLabel('2026-08-17T17:00:00Z', 6 * 60 * 60, span)
    const friday = bucketLabel('2026-08-21T17:00:00Z', 6 * 60 * 60, span)
    expect(monday).not.toBe(friday)
  })
})
