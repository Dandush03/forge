/**
 * The gallery's sample data.
 *
 * Shaped like what a queue actually reports — a throughput series with a much smaller failure
 * series beside it — because a demo over two similar curves hides every axis-scaling bug the real
 * thing has.
 *
 * **Generated per period, the way a backend would.** It used to be a fixed sixty minutes, which
 * meant a period button longer than an hour showed the same sixty points and the control looked
 * broken. Asking for seven days now returns seven days, bucketed so the count stays drawable.
 *
 * Deterministic: a seeded generator rather than `Math.random`, so a browser test asserting a
 * tooltip's contents keeps asserting the same number tomorrow.
 */
import { pickBucketSecs } from '@dandush03/jobs-vue'

/** One bucket of the sample series. */
export interface Point {
  /** When the bucket starts, so a label can be formatted at the right precision. */
  readonly at: string
  readonly done: number
  readonly failed: number
}

/** A tiny LCG. Not good randomness; entirely reproducible, which is the point. */
function lcg(seed: number): () => number {
  let state = seed
  return () => {
    state = (state * 1103515245 + 12345) % 2147483648
    return state / 2147483648
  }
}

/**
 * The instant the sample data ends.
 *
 * Fixed rather than `Date.now()`: every label, tooltip and assertion in this gallery would
 * otherwise change by the minute, and a browser test cannot pin a moving target.
 */
export const SERIES_END = Date.parse('2026-08-22T18:00:00Z')

/**
 * `spanSecs` of traffic, bucketed to stay drawable.
 *
 * The bucket size comes from the same ladder the charts use, so the point count lands in the range
 * a plot can actually render — a week at minute resolution is ten thousand points and an unreadable
 * smear.
 */
export function series(spanSecs: number): Point[] {
  const bucketSecs = pickBucketSecs(spanSecs)
  const count = Math.max(Math.floor(spanSecs / bucketSecs), 2)
  // Seeded by the span, so each period has its own shape rather than a rescaled copy of the last.
  const rand = lcg(20260822 + spanSecs)
  const start = SERIES_END - count * bucketSecs * 1000
  return Array.from({ length: count }, (_, i) => {
    const wave = Math.sin((i / count) * Math.PI * 2) * 40 + 60
    return {
      at: new Date(start + i * bucketSecs * 1000).toISOString(),
      done: Math.round(wave + rand() * 20),
      failed: Math.round(rand() * 6),
    }
  })
}

/** The bucket size `series` chose for a span, so a caller can label at the same precision. */
export function bucketFor(spanSecs: number): number {
  return pickBucketSecs(spanSecs)
}
