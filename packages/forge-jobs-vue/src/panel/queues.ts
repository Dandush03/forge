/**
 * What a queue card computes.
 *
 * Ported from the helper half of `forge-jobs-ui::overview`. Small, and separate,
 * because the clamps are a correctness question: a max-workers field that accepts
 * whatever was typed lets an operator ask a host for four thousand workers.
 */
import type { QueueProcessDto } from '../api/generated'
import { secondsSince } from './format'

/** A worker heard from this recently is healthy. */
export const HEARTBEAT_OK_SECS = 30
/** Beyond this it is a warning; beyond that, down. */
export const HEARTBEAT_WARN_SECS = 90

/** The bounds each numeric field on a card accepts. */
export const LIMITS = {
  workers: { min: 0, max: 64 },
  retainDone: { min: 0, max: 365 },
  retainDead: { min: 0, max: 3650 },
  backoffSecs: { min: 1, max: 86400 },
} as const

/** A number from an input, clamped, or `null` when it was not a number at all. */
export function clampedInput(raw: string, min: number, max: number): number | null {
  const n = Number.parseInt(raw, 10)
  return Number.isNaN(n) ? null : Math.min(Math.max(n, min), max)
}

/** The card's status dot: paused, no workers at all, or running. */
export function pulseClass(paused: boolean, liveWorkers: number): string {
  if (paused) {
    return 'queue-card-dot is-paused'
  }
  return liveWorkers === 0 ? 'queue-card-dot is-down' : 'queue-card-dot is-live'
}

/** A worker's heartbeat class, by how long ago it last spoke. */
export function heartbeatClass(process: QueueProcessDto, now: number): string {
  const age = secondsSince(process.heartbeat_at, now)
  if (age <= HEARTBEAT_OK_SECS) {
    return 'hb is-ok'
  }
  return age <= HEARTBEAT_WARN_SECS ? 'hb is-warn' : 'hb is-down'
}

/** How long ago, largest unit only. */
export function uptimeLabel(startedAt: string, now: number): string {
  const secs = secondsSince(startedAt, now)
  if (secs < 60) {
    return `${secs}s`
  }
  if (secs < 3600) {
    return `${Math.floor(secs / 60)}m`
  }
  if (secs < 86400) {
    return `${Math.floor(secs / 3600)}h`
  }
  return `${Math.floor(secs / 86400)}d`
}

/**
 * Seconds left on a throttle cool-down, or `null` when there is none.
 *
 * A deadline already passed is `null` rather than zero: the queue is claiming
 * again, and a badge reading "resuming in 0s" that never clears is worse than no
 * badge.
 */
export function throttleRemaining(until: string | null, now: number): number | null {
  if (until === null) {
    return null
  }
  const secs = Math.ceil((new Date(until).getTime() - now) / 1000)
  return secs > 0 ? secs : null
}

/**
 * The count chips, in lifecycle order.
 *
 * `summary` differs from `label` for one of them: a card says `failed`, and the
 * cross-queue strip says `retrying` — on a single queue the number is a fact about
 * those rows, while across the whole panel it is the answer to "how much work is
 * currently being re-attempted".
 */
export const COUNT_CHIPS = [
  { key: 'pending', status: 'pending', label: 'pending', summary: 'pending' },
  { key: 'scheduled', status: 'scheduled', label: 'scheduled', summary: 'scheduled' },
  { key: 'in_progress', status: 'in_progress', label: 'in-flight', summary: 'in-flight' },
  { key: 'done', status: 'done', label: 'done', summary: 'done' },
  { key: 'failed', status: 'failed', label: 'failed', summary: 'retrying' },
  { key: 'dead', status: 'dead', label: 'dead', summary: 'dead' },
] as const

/** Add up every queue's counts, for the Overview's summary strip. */
export function sumCounts(
  queues: readonly { counts: Record<string, number> }[],
): Record<string, number> {
  const total: Record<string, number> = {}
  for (const chip of COUNT_CHIPS) {
    total[chip.key] = queues.reduce((n, q) => n + (q.counts[chip.key] ?? 0), 0)
  }
  return total
}
