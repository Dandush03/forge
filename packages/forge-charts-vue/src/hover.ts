/**
 * Hover state and the pixel-to-index math behind it.
 *
 * Ported from `forge-charts::hover`.
 */

/**
 * Where the cursor is in the chart.
 *
 * `clientX` / `clientY` are viewport-relative CSS pixels — what `MouseEvent`
 * reports — so the tooltip can position itself against its containing block with
 * an inline style.
 */
export interface HoverState {
  /** Index into the chart's data. */
  readonly index: number
  readonly clientX: number
  readonly clientY: number
}

/**
 * Snap a client-X pixel coordinate to the nearest data-point index.
 *
 * `plotLeft` and `plotWidth` come from the SVG element's bounding rect. A single
 * point always answers 0, and pixels outside the plot clamp to the nearest end
 * rather than producing an index the data does not have.
 */
export function pixelToIndex(
  clientX: number,
  plotLeft: number,
  plotWidth: number,
  nPoints: number,
): number {
  if (nPoints <= 1 || plotWidth <= 0) {
    return 0
  }
  const last = nPoints - 1
  const fraction = Math.min(Math.max((clientX - plotLeft) / plotWidth, 0), 1)
  return Math.min(Math.round(fraction * last), last)
}
