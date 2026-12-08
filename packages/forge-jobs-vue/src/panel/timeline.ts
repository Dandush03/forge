/**
 * What the timeline is looking at, and how a drag changes it.
 *
 * Ported from the state half of `forge-jobs-ui::timeline`. Split out from the
 * component because the interesting part is arithmetic on time windows — and
 * because `now` can then be a parameter instead of a clock, so a test asserts a
 * fixed answer rather than one that drifts.
 *
 * The split the Rust module documents holds here too: a {@link ViewSpec} is what
 * the operator *asked for*, and the buckets are what came back. Nothing derived
 * from the response feeds back into the spec, so a five-second poll cannot
 * retrigger its own fetch.
 */
import type { TimelineBucket } from '../api/generated'
import { pickBucketSecs } from './format'

/** One button in the timeline's header. */
export interface Preset {
  readonly label: string
  readonly secs: number
}

/** Shortest first, so reading left to right is the same direction as zooming in. */
export const PRESETS: readonly Preset[] = [
  { label: '5m', secs: 5 * 60 },
  { label: '30m', secs: 30 * 60 },
  { label: '1h', secs: 60 * 60 },
  { label: '3h', secs: 3 * 60 * 60 },
  { label: '6h', secs: 6 * 60 * 60 },
  { label: '12h', secs: 12 * 60 * 60 },
  { label: '24h', secs: 24 * 60 * 60 },
  { label: '7d', secs: 7 * 24 * 60 * 60 },
]

/**
 * `1h` on first mount: recent enough to answer "what is happening right now",
 * long enough that a quiet queue does not look like a broken one.
 */
export const DEFAULT_PRESET_IDX = 2

/** A rolling window, ending at whenever the fetch happens. */
export interface PresetSpec {
  readonly kind: 'preset'
  readonly index: number
}

/** A window pinned by a drag. Polling still re-fetches it, so it keeps filling in. */
export interface PinnedSpec {
  readonly kind: 'pinned'
  readonly from: string
  readonly to: string
  readonly bucketSecs: number
}

/** What the next fetch should ask for. */
export type ViewSpec = PresetSpec | PinnedSpec

/** A concrete window, as the API takes it. */
export interface Window {
  readonly from: string
  readonly to: string
  readonly bucketSecs: number
}

/**
 * Turn intent into a window.
 *
 * `now` is a parameter, not `Date.now()`: this is the one place the timeline
 * touches the clock, and passing it in is what makes the rest of the module a
 * pure function of its inputs.
 *
 * An out-of-range preset index falls back to the default rather than throwing —
 * the index comes from a button list, and a panel that blanks because a host
 * passed a bad number is worse than one showing the default hour.
 */
export function resolveSpec(spec: ViewSpec, now: number): Window {
  if (spec.kind === 'pinned') {
    return { from: spec.from, to: spec.to, bucketSecs: spec.bucketSecs }
  }
  const preset = PRESETS[spec.index] ?? PRESETS[DEFAULT_PRESET_IDX]!
  const to = new Date(now)
  const from = new Date(now - preset.secs * 1000)
  return {
    from: from.toISOString(),
    to: to.toISOString(),
    bucketSecs: pickBucketSecs(preset.secs),
  }
}

/**
 * The window a drag selected, or `null` when it selected nothing real.
 *
 * The end bucket is included **whole**: its `at` anchors its start, so a window
 * ending there would drop the very data point the operator dragged to. The new
 * bucket size is chosen for the narrower span, which is what makes drilling in
 * step the x-axis down towards per-second.
 */
export function composeZoom(
  buckets: readonly TimelineBucket[],
  fromIndex: number,
  toIndex: number,
  bucketSecs: number,
): PinnedSpec | null {
  const start = buckets[fromIndex]
  const end = buckets[toIndex]
  if (start === undefined || end === undefined) {
    return null
  }
  const from = new Date(start.at)
  const to = new Date(new Date(end.at).getTime() + bucketSecs * 1000)
  return {
    kind: 'pinned',
    from: from.toISOString(),
    to: to.toISOString(),
    bucketSecs: pickBucketSecs((to.getTime() - from.getTime()) / 1000),
  }
}

/** What the header counts up across the window. */
export interface Totals {
  readonly enqueued: number
  readonly retried: number
  readonly completed: number
  readonly failed: number
}

/**
 * Whether the response folds in the per-minute aggregates of delete-on-success
 * queues at a resolution finer than a minute: each such minute sits whole in the
 * bucket where it starts, and the header says so. An older server omits the flag.
 */
export function minuteResolution(buckets: readonly TimelineBucket[]): boolean {
  return buckets.some((b) => b.aggregate_minute_resolution === true)
}

/** Sum the visible buckets. */
export function totals(buckets: readonly TimelineBucket[]): Totals {
  return buckets.reduce<Totals>(
    (acc, b) => ({
      enqueued: acc.enqueued + b.enqueued,
      retried: acc.retried + b.retried,
      completed: acc.completed + b.completed,
      failed: acc.failed + b.failed,
    }),
    { enqueued: 0, retried: 0, completed: 0, failed: 0 },
  )
}
