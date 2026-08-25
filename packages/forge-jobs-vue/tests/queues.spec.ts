/**
 * The queue card's helpers.
 *
 * The clamps are a correctness question, not cosmetics: an unclamped max-workers
 * field lets an operator ask a host for four thousand workers, and the host will
 * try.
 */
import { describe, expect, it } from 'vitest'

import type { QueueProcessDto } from '../src/api/generated'
import {
  COUNT_CHIPS,
  HEARTBEAT_OK_SECS,
  HEARTBEAT_WARN_SECS,
  LIMITS,
  clampedInput,
  heartbeatClass,
  pulseClass,
  sumCounts,
  throttleRemaining,
  uptimeLabel,
} from '../src/panel/queues'

const NOW = Date.parse('2026-08-22T12:00:00Z')

/** A process last heard from `age` seconds ago. */
function process(age: number, over: Partial<QueueProcessDto> = {}): QueueProcessDto {
  return {
    process_id: 'p1',
    queue_name: 'default',
    host_id: 'h1',
    started_at: new Date(NOW - 3600_000).toISOString(),
    heartbeat_at: new Date(NOW - age * 1000).toISOString(),
    current_job_id: null,
    ...over,
  }
}

describe('clampedInput', () => {
  it('holds a value inside its bounds', () => {
    expect(clampedInput('9999', 0, 64)).toBe(64)
    expect(clampedInput('-4', 0, 64)).toBe(0)
    expect(clampedInput('8', 0, 64)).toBe(8)
  })

  it('is null for text that is not a number', () => {
    expect(clampedInput('', 0, 64)).toBeNull()
    expect(clampedInput('abc', 0, 64)).toBeNull()
  })

  it('bounds every field the card offers', () => {
    expect(LIMITS.workers.max).toBe(64)
    expect(LIMITS.retainDone.max).toBe(365)
    expect(LIMITS.retainDead.max).toBe(3650)
    expect(LIMITS.backoffSecs.min).toBe(1)
  })
})

describe('pulseClass', () => {
  it('says paused before it says anything else', () => {
    expect(pulseClass(true, 0)).toContain('is-paused')
    expect(pulseClass(true, 4)).toContain('is-paused')
  })

  it('distinguishes running from nobody home', () => {
    expect(pulseClass(false, 0)).toContain('is-down')
    expect(pulseClass(false, 1)).toContain('is-live')
  })
})

describe('heartbeatClass', () => {
  it('is healthy inside the window', () => {
    expect(heartbeatClass(process(HEARTBEAT_OK_SECS), NOW)).toContain('is-ok')
  })

  it('warns past it', () => {
    expect(heartbeatClass(process(HEARTBEAT_OK_SECS + 1), NOW)).toContain('is-warn')
  })

  it('calls it down past the second threshold', () => {
    expect(heartbeatClass(process(HEARTBEAT_WARN_SECS + 1), NOW)).toContain('is-down')
  })
})

describe('uptimeLabel', () => {
  const since = (secs: number) => new Date(NOW - secs * 1000).toISOString()

  it('uses the largest unit that fits', () => {
    expect(uptimeLabel(since(30), NOW)).toBe('30s')
    expect(uptimeLabel(since(120), NOW)).toBe('2m')
    expect(uptimeLabel(since(7200), NOW)).toBe('2h')
    expect(uptimeLabel(since(3 * 86400), NOW)).toBe('3d')
  })
})

describe('throttleRemaining', () => {
  it('is null when nothing is throttled', () => {
    expect(throttleRemaining(null, NOW)).toBeNull()
  })

  it('counts the seconds left', () => {
    expect(throttleRemaining(new Date(NOW + 12_000).toISOString(), NOW)).toBe(12)
  })

  it('is null once it has elapsed, rather than a badge stuck at zero', () => {
    expect(throttleRemaining(new Date(NOW - 1000).toISOString(), NOW)).toBeNull()
  })
})

describe('sumCounts', () => {
  it('adds every status across every queue', () => {
    const totals = sumCounts([
      { counts: { pending: 1, scheduled: 2, in_progress: 3, done: 4, failed: 5, dead: 6 } },
      { counts: { pending: 1, scheduled: 0, in_progress: 0, done: 1, failed: 0, dead: 0 } },
    ])
    expect(totals).toEqual({
      pending: 2,
      scheduled: 2,
      in_progress: 3,
      done: 5,
      failed: 5,
      dead: 6,
    })
  })

  it('is all zeroes with no queues, not an empty object', () => {
    expect(Object.keys(sumCounts([]))).toHaveLength(COUNT_CHIPS.length)
    expect(sumCounts([]).pending).toBe(0)
  })
})

describe('COUNT_CHIPS', () => {
  it('renames one chip for the cross-queue strip', () => {
    // A card says `failed`; the panel-wide strip says `retrying`, which is what the
    // number means once it is summed across queues.
    const failedChip = COUNT_CHIPS.find((c) => c.key === 'failed')
    expect(failedChip?.label).toBe('failed')
    expect(failedChip?.summary).toBe('retrying')
  })

  it('covers the whole lifecycle exactly once', () => {
    expect(COUNT_CHIPS.map((c) => c.key)).toEqual([
      'pending',
      'scheduled',
      'in_progress',
      'done',
      'failed',
      'dead',
    ])
  })
})
