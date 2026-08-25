/**
 * Every number the panel puts on screen, turned into text.
 *
 * Ported from `forge-jobs-ui`'s `chart_fmt` and the formatting half of its
 * `timeline` module. Pure functions in one place, because a byte count formatted
 * two different ways in two panels is how a reader stops trusting either.
 */

/**
 * The rollup's base granularity, in seconds. Matches
 * `crates/forge-jobs/src/runtime/metrics.rs` — the metrics panels fetch and label
 * at this resolution.
 */
export const BUCKET_SECS = 60

/**
 * A byte count with a binary unit.
 *
 * Sub-kilobyte stays whole (`512 B`); everything above gets one decimal
 * (`1.5 KB`), because `1 GB` and `1.9 GB` are not the same amount of trouble.
 */
export function formatBytes(v: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB']
  let x = Math.max(v, 0)
  let i = 0
  while (x >= 1024 && i < units.length - 1) {
    x /= 1024
    i += 1
  }
  return i === 0 ? `${x.toFixed(0)} ${units[i]}` : `${x.toFixed(1)} ${units[i]}`
}

/**
 * A percentage.
 *
 * Whole percent at or above 1, one decimal below. Without the split, a near-idle
 * CPU axis prints `0%` on every tick and the chart says nothing.
 */
export function formatPercent(v: number): string {
  if (v >= 1) {
    return `${v.toFixed(0)}%`
  }
  return v === 0 ? '0%' : `${v.toFixed(1)}%`
}

/** A whole count, for throughput and connection-pool axes. */
export function formatCount(v: number): string {
  return String(Math.round(v))
}

/**
 * A duration, as its two most significant non-zero units — `2h 46m`, `1s 500ms`,
 * `850ms`.
 *
 * Two units and no more: a flat `10000s` is unreadable, and the third unit never
 * changes a decision. Months are the 30-day approximation, which is fine for a
 * latency readout and wrong for a calendar.
 */
export function formatMs(ms: number): string {
  const units: [number, string][] = [
    [30 * 24 * 60 * 60 * 1000, 'mo'],
    [7 * 24 * 60 * 60 * 1000, 'w'],
    [24 * 60 * 60 * 1000, 'd'],
    [60 * 60 * 1000, 'h'],
    [60 * 1000, 'm'],
    [1000, 's'],
    [1, 'ms'],
  ]
  let rem = Math.max(Math.round(ms), 0)
  if (rem === 0) {
    return '0ms'
  }
  const parts: string[] = []
  for (const [size, suffix] of units) {
    if (rem >= size) {
      parts.push(`${Math.floor(rem / size)}${suffix}`)
      rem %= size
      if (parts.length === 2) {
        break
      }
    }
  }
  return parts.join(' ')
}

/**
 * A bucket size, for the header that tells the reader what resolution they are
 * looking at. `60` → `1m`, `3600` → `1h`. Odd values fall back to raw seconds.
 */
export function formatBucketSize(secs: number): string {
  const day = 24 * 60 * 60
  if (secs >= day && secs % day === 0) {
    return `${secs / day}d`
  }
  if (secs >= 3600 && secs % 3600 === 0) {
    return `${secs / 3600}h`
  }
  if (secs >= 60 && secs % 60 === 0) {
    return `${secs / 60}m`
  }
  return `${secs}s`
}

/**
 * The x-axis label for one bucket, in the reader's own timezone.
 *
 * The format steps up with granularity: a day-bucketed view shows a weekday, a minute-bucketed one
 * shows `HH:MM`, and a per-second zoom shows the seconds it is actually resolving.
 *
 * **`spanSecs` matters as much as the bucket.** A week at six-hour buckets was labelled
 * `13:00 17:00 21:00 01:00 …` — a wall clock repeating every day, so two ticks four days apart read
 * identically. The bucket decides how *precise* a label is; the span decides whether it needs a
 * date at all. Omit it and the old bucket-only rule applies, which is right for anything inside a
 * single day.
 */
export function bucketLabel(at: string, bucketSecs: number, spanSecs?: number): string {
  const d = new Date(at)
  const crossesDays = spanSecs !== undefined && spanSecs > 36 * 60 * 60
  if (bucketSecs >= 24 * 60 * 60) {
    return d.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric' })
  }
  const time: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', hour12: false }
  if (bucketSecs < 60) {
    time.second = '2-digit'
  }
  if (crossesDays) {
    // Day and time both: over a week, "17:00" alone names seven different instants.
    time.day = 'numeric'
    time.month = 'short'
  }
  return crossesDays
    ? d.toLocaleString(undefined, time)
    : d.toLocaleTimeString(undefined, time)
}

/**
 * A bucket size giving roughly 30–100 buckets across `spanSecs`.
 *
 * The smallest rung of a deliberately sparse, human-friendly ladder that keeps the
 * count at or below 100 — below about 10 pixels per bucket nothing is hoverable,
 * which on a 1280px display is where 100 lands. Absurd spans fall back to daily.
 */
export function pickBucketSecs(spanSecs: number): number {
  const ladder = [1, 5, 15, 30, 60, 300, 900, 1800, 3600, 7200, 21600, 43200, 86400]
  const total = Math.max(spanSecs, 0)
  return ladder.find((b) => total / b <= 100) ?? 86400
}

/** How long ago, in whole seconds, never negative. For heartbeat columns. */
export function secondsSince(at: string, now: number): number {
  return Math.max(Math.floor((now - new Date(at).getTime()) / 1000), 0)
}

/** `12s ago`, from a timestamp. */
export function agoLabel(at: string, now: number): string {
  return `${secondsSince(at, now)}s ago`
}

/**
 * When something in the future will happen, in words — `in 45s`, `in 3h`,
 * `in 2d 4h`.
 *
 * Something already due reads "any moment now" rather than a negative interval:
 * the row is waiting on the next worker claim, not overdue in any way the operator
 * needs to act on.
 */
export function firesIn(at: string, now: number): string {
  const delta = Math.floor((new Date(at).getTime() - now) / 1000)
  if (delta <= 0) {
    return 'any moment now'
  }
  if (delta < 60) {
    return `in ${delta}s`
  }
  if (delta < 3600) {
    return `in ${Math.floor(delta / 60)}m`
  }
  if (delta < 86400) {
    return `in ${Math.floor(delta / 3600)}h`
  }
  const days = Math.floor(delta / 86400)
  const hours = Math.floor((delta % 86400) / 3600)
  return hours === 0 ? `in ${days}d` : `in ${days}d ${hours}h`
}

/** A local `YYYY-MM-DD HH:MM`. The full timestamp goes in the element's title. */
export function absoluteMinute(at: string): string {
  const d = new Date(at)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}
