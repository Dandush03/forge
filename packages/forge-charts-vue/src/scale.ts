/**
 * Value ↔ pixel mapping. Pure math; trivially testable.
 *
 * Ported from `forge-charts::scale`, behaviour for behaviour — including the two
 * guards, which exist for reasons a reimplementation would otherwise rediscover
 * the hard way.
 */

/**
 * Maps a data value in `[0, max]` to an SVG Y coordinate in `[0, height]`.
 *
 * Y=0 is the top of the chart and Y=height the baseline, so **larger values map to
 * smaller Y**. `max === 0` is treated as 1 to avoid dividing by zero — a chart with
 * no data still draws a flat baseline rather than a row of `NaN`. Negative values
 * clamp to 0; the series API is unsigned.
 */
export function valueToY(value: number, max: number, height: number): number {
  const safeMax = max > 0 ? max : 1
  const clamped = Math.max(value, 0)
  return height - (clamped / safeMax) * height
}

/**
 * Inverse of {@link valueToY}. Converts a crosshair Y back to a data-space value.
 */
export function yToValue(y: number, max: number, height: number): number {
  const safeMax = max > 0 ? max : 1
  const safeHeight = height > 0 ? height : 1
  return (1 - y / safeHeight) * safeMax
}

/**
 * Maps a data-point index in `0..nPoints` to an SVG X coordinate in `[0, width]`.
 *
 * Evenly spaced: the first point sits at x=0 and the last at x=width. With a single
 * point the result is always 0 — it sits at the left edge rather than dividing by
 * zero.
 */
export function indexToX(index: number, nPoints: number, width: number): number {
  if (nPoints <= 1) {
    return 0
  }
  return (index / (nPoints - 1)) * width
}
