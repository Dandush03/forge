/**
 * The render model: data plus series metadata, flattened into the parallel
 * arrays every later stage reads.
 *
 * Ported from the private half of `forge-charts::chart`. Pure — no signals, no
 * DOM — which is why it lives in its own module rather than inside the SFC.
 */

import type { Series } from './series'
import type { ZoomRange } from './zoom'

/** One series' values, aligned index-for-index with {@link RenderModel.labels}. */
export interface SeriesValues {
  readonly name: string
  readonly colorClass: string
  readonly values: readonly number[]
}

/** Everything a chart body needs, derived from the data once per change. */
export interface RenderModel {
  readonly labels: readonly string[]
  readonly series: readonly SeriesValues[]
  readonly yMax: number
  /**
   * No data, or no series declared. The body renders the placeholder instead of
   * an empty pair of axes.
   */
  readonly empty: boolean
}

/**
 * Flatten rows into per-series value arrays.
 *
 * A row whose `yValues` is shorter than the declared series list is **zero-filled**
 * rather than dropped: a series the caller declared and then failed to supply is a
 * caller bug, and a chart that silently renders fewer areas than its own legend
 * claims hides it.
 */
export function buildModel<T>(
  data: readonly T[],
  xLabel: (row: T) => string,
  yValues: (row: T) => number[],
  seriesMeta: readonly Series[],
): RenderModel {
  if (data.length === 0 || seriesMeta.length === 0) {
    return { labels: [], series: [], yMax: 0, empty: true }
  }
  const labels = data.map(xLabel)
  const series = seriesMeta.map((s) => ({
    name: s.name,
    colorClass: s.colorClass,
    values: [] as number[],
  }))
  for (const row of data) {
    const ys = yValues(row)
    series.forEach((slot, i) => slot.values.push(ys[i] ?? 0))
  }
  return { labels, series, yMax: maxOf(series), empty: false }
}

/**
 * Drop the series a legend click hid, and rescale `yMax` to the survivors so the
 * axis fits what is actually drawn.
 *
 * `empty` stays keyed on the data, not on visibility: hiding every series shows an
 * empty plot **with its axes**, not the "no data" placeholder. The two states mean
 * different things — one is "nothing arrived", the other is "you turned it off".
 */
export function filterHidden(model: RenderModel, hidden: ReadonlySet<string>): RenderModel {
  if (hidden.size === 0) {
    return model
  }
  const series = model.series.filter((s) => !hidden.has(s.colorClass))
  return { ...model, series, yMax: maxOf(series) }
}

/**
 * Trim a model to a zoom range in **original-index** space, recomputing `yMax`
 * within the window so a zoom rescales both axes.
 *
 * A range starting past the end returns the model unchanged rather than an empty
 * one: the caller composed it from a stale window, and blanking the chart would
 * lose the data that is still there.
 */
export function sliceModel(model: RenderModel, zoom: ZoomRange | null): RenderModel {
  const n = model.labels.length
  if (zoom === null || n === 0 || zoom.fromIndex >= n) {
    return model
  }
  const to = Math.min(zoom.toIndex, n - 1)
  const from = Math.min(zoom.fromIndex, to)
  const series = model.series.map((s) => ({
    name: s.name,
    colorClass: s.colorClass,
    values: s.values.slice(from, to + 1),
  }))
  return {
    labels: model.labels.slice(from, to + 1),
    series,
    yMax: maxOf(series),
    empty: false,
  }
}

/** The largest value across every series, or zero when there are none. */
function maxOf(series: readonly SeriesValues[]): number {
  return series.reduce((max, s) => s.values.reduce((m, v) => Math.max(m, v), max), 0)
}

/**
 * A y-axis tick as text: whole numbers plain, everything else to one decimal.
 *
 * `v % 1` stands in for Rust's `fract()` — both truncate toward zero, so the two
 * agree on negatives as well as positives. `toFixed(0)` rather than `String()`
 * because a large tick would otherwise render in exponent form, which the Rust's
 * `{:.0}` never does.
 */
export function formatYTick(v: number): string {
  return Math.abs(v % 1) < 1e-9 ? Math.round(v).toFixed(0) : v.toFixed(1)
}
