/**
 * One line per worker: how per-host series become the rows a chart draws.
 *
 * Ported from `forge-jobs-ui::overlay`. Shared by the Resources and DB-health
 * panels, which both fetch series keyed by `host_id` and overlay one line each.
 * The alignment rule lives here rather than in either panel because the two share
 * a crosshair, and a divergence would desync them without anything looking wrong.
 */

/**
 * Series colour classes cycled across workers, mapped in `panel.css` to
 * `--charts-series-worker-N`.
 *
 * It wraps past six. On a busy chart, adjacent lines being distinguishable matters
 * more than every line in a large cluster being globally unique.
 */
const WORKER_CLASSES = ['worker-0', 'worker-1', 'worker-2', 'worker-3', 'worker-4', 'worker-5']

/** The palette slot for the `i`-th worker. */
export function workerClass(i: number): string {
  return WORKER_CLASSES[i % WORKER_CLASSES.length]!
}

/** Which host's buckets feed a line, and what to call it. */
export interface WorkerMeta {
  readonly host: string
  readonly name: string
}

/** One instant across every worker, in the panel's worker order. */
export interface OverlayBucket {
  readonly at: string
  readonly vals: readonly number[]
}

/** A per-host series, as both panels' DTOs happen to shape it. */
export interface HostSeries<B> {
  readonly host: string
  readonly name: string | null
  readonly buckets: readonly B[]
}

/**
 * What to call a worker: its composed pod name, or its `host_id` when it set no
 * prefix or has aged out of the live pod set.
 */
export function displayName(series: HostSeries<unknown>): string {
  return series.name ?? series.host
}

/**
 * The workers a chart draws, in a stable order.
 *
 * Sorted by name then host so a worker keeps the same colour across polls —
 * unsorted, a roster that comes back in a different order every five seconds makes
 * every line change colour under the reader.
 */
export function workerOrder(series: readonly HostSeries<unknown>[]): WorkerMeta[] {
  return series
    .map((s) => ({ host: s.host, name: displayName(s) }))
    .sort((a, b) => a.name.localeCompare(b.name) || a.host.localeCompare(b.host))
}

/**
 * Merge per-host series into per-instant rows, one value per worker in `order`.
 *
 * The spine is the longest series, and a worker missing a bucket reads **zero**
 * rather than being skipped. That keeps every line index-aligned, which is what
 * the shared crosshair depends on: index `i` has to be the same instant on every
 * chart in the section.
 */
export function mergeOverlay<B>(
  series: readonly HostSeries<B>[],
  order: readonly WorkerMeta[],
  at: (bucket: B) => string,
  pick: (bucket: B) => number,
): OverlayBucket[] {
  const byHost = new Map(series.map((s) => [s.host, s]))
  // The longest series is the spine, and its own buckets supply the timestamps.
  // The Rust takes them from the first series that has a bucket at each index;
  // the host series share an aligned grid, so the two agree — and mapping over
  // the longest one directly means there is no index that might not be there.
  const spine = series.reduce<readonly B[]>(
    (longest, s) => (s.buckets.length > longest.length ? s.buckets : longest),
    [],
  )
  return spine.map((bucket, i) => ({
    at: at(bucket),
    vals: order.map((w) => {
      const theirs = byHost.get(w.host)?.buckets[i]
      return theirs === undefined ? 0 : pick(theirs)
    }),
  }))
}

/** A percentage, as the overlay tooltips render it. */
export function pctValue(v: number): string {
  return `${v.toFixed(1)}%`
}
