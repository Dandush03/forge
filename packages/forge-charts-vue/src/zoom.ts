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

/** Which way to move a window. */
export type PanDirection = 'earlier' | 'later'

/**
 * Slide a committed window along the data, keeping its width.
 *
 * A chart you can zoom into but never move is half a control: having narrowed to five minutes,
 * the only way to see the next five was to reset and start again.
 *
 * It moves by **most of a window, not all of it** — {@link PAN_OVERLAP} points stay on screen, so
 * the step keeps a shared edge with what you were just looking at and a spike straddling the
 * boundary is not lost between two views.
 *
 * Returns `null` when the window is already against that end, which is what lets a caller disable
 * the control rather than offer a press that does nothing.
 */
export function panZoom(
  range: ZoomRange,
  nPoints: number,
  direction: PanDirection,
): ZoomRange | null {
  const last = nPoints - 1
  const width = zoomLength(range)
  const step = Math.max(width - PAN_OVERLAP, 1)
  if (direction === 'later') {
    if (range.toIndex >= last) {
      return null
    }
    const to = Math.min(range.toIndex + step, last)
    return { fromIndex: to - width + 1, toIndex: to }
  }
  if (range.fromIndex <= 0) {
    return null
  }
  const from = Math.max(range.fromIndex - step, 0)
  return { fromIndex: from, toIndex: from + width - 1 }
}

/**
 * How many points two neighbouring windows share.
 *
 * One point would be enough to guarantee continuity; two means a peak sitting exactly on the
 * boundary is fully visible in both views rather than clipped in each.
 */
export const PAN_OVERLAP = 2

/**
 * Put a window at a chosen start, keeping its width.
 *
 * Stepping is for the next stretch; this is for *that* stretch. Without it, reaching a point an
 * hour away means pressing the arrow eight times or resetting and re-dragging — which is what a
 * scrubber under the chart is for.
 *
 * The start is clamped so the window always stays inside the data, so a caller can hand this a
 * raw slider value without checking it first.
 */
export function seekZoom(range: ZoomRange, nPoints: number, fromIndex: number): ZoomRange {
  const width = zoomLength(range)
  const furthest = Math.max(nPoints - width, 0)
  const from = Math.min(Math.max(Math.round(fromIndex), 0), furthest)
  return { fromIndex: from, toIndex: Math.min(from + width - 1, Math.max(nPoints - 1, 0)) }
}
