/**
 * Drag-to-zoom range selection.
 *
 * Pure data and math; the chart wires it to pointer events. Ported from
 * `forge-charts::zoom`.
 */

/**
 * A committed zoom range in **data index space**, inclusive at both ends.
 *
 * The indices address the chart's original unsliced data. The chart slices the
 * rendered view by this range and offsets the hovered index back into the original
 * space before handing it to the tooltip.
 */
export interface ZoomRange {
  readonly fromIndex: number
  readonly toIndex: number
}

/**
 * The smallest drag that counts as a zoom, in data points.
 *
 * Anything shorter is a click. Without this, a twitch during a click snaps the
 * chart to a single point.
 */
export const MIN_ZOOM_SPAN = 2

/** How many points a range covers, inclusive. */
export function zoomLength(range: ZoomRange): number {
  return range.toIndex - range.fromIndex + 1
}

/** Whether a range covers nothing. */
export function zoomIsEmpty(range: ZoomRange): boolean {
  return range.fromIndex > range.toIndex
}

/** Translate a display index back to the original, unsliced index. */
export function offsetToOriginal(range: ZoomRange, displayIndex: number): number {
  return range.fromIndex + displayIndex
}

/**
 * Build a range from the two indices a drag produced.
 *
 * Auto-orients, so a right-to-left drag works, and clamps to the available data.
 * Returns `null` when the drag is too short to be useful — see
 * {@link MIN_ZOOM_SPAN}.
 */
export function commitDrag(a: number, b: number, nPoints: number): ZoomRange | null {
  if (nPoints === 0) {
    return null
  }
  const last = nPoints - 1
  const lo = Math.min(Math.min(a, b), last)
  const hi = Math.min(Math.max(a, b), last)
  if (hi - lo + 1 < MIN_ZOOM_SPAN) {
    return null
  }
  return { fromIndex: lo, toIndex: hi }
}
