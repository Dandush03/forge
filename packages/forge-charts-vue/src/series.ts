/**
 * Series metadata. Drives the legend and the per-series CSS colour hooks.
 *
 * Ported from `forge-charts::series`.
 */

/**
 * What geometry a {@link Series} renders.
 *
 * Only `area` today, matching the Rust. A string union rather than an enum so
 * adding a kind later is not a breaking change for a consumer that switched on it
 * — the same reason the Rust marks it `#[non_exhaustive]`.
 */
export type SeriesKind = 'area'

/**
 * One series in a chart: a display name and a CSS-class fragment for theming.
 *
 * `colorClass` becomes part of the class on the rendered SVG group —
 * `charts-series charts-series-<colorClass>` — which a consumer hooks with its own
 * CSS, or by setting the `--charts-series-<color>` variables the bundled
 * stylesheet reads.
 */
export interface Series {
  readonly name: string
  readonly colorClass: string
  readonly kind: SeriesKind
}

/** A filled area series. The common case. */
export function areaSeries(name: string, colorClass: string): Series {
  return { name, colorClass, kind: 'area' }
}
