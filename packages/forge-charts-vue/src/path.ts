/**
 * SVG path generation for area + line series.
 *
 * Straight-line connections, matching `forge-charts::path`. Both functions emit
 * SVG-valid path strings; a later switch to smooth curves would not change the
 * shape of this surface.
 *
 * **Two decimal places, and it matters.** The Rust writes `{:.2}` and so does
 * this: `tests/path.spec.ts` compares whole path strings against the Rust's own
 * assertions, which is the cheapest way to know the two charts draw the same
 * picture rather than merely similar ones.
 */
import { indexToX, valueToY } from './scale'

/** Fixed to two decimals, the way Rust's `{:.2}` renders it. */
function px(n: number): string {
  return n.toFixed(2)
}

/** Every point, as `M x,y L x,y …`. Shared by both paths. */
function trace(values: readonly number[], max: number, width: number, height: number): string {
  const n = values.length
  return values
    .map((v, i) => {
      const point = `${px(indexToX(i, n, width))},${px(valueToY(v, max, height))}`
      return i === 0 ? `M ${point}` : ` L ${point}`
    })
    .join('')
}

/**
 * The `d` attribute for a closed area filling the region under the curve down to
 * the baseline.
 *
 * `M x0,y0 L x1,y1 … L xN,yN L xN,height L x0,height Z`
 */
export function areaPath(
  values: readonly number[],
  max: number,
  width: number,
  height: number,
): string {
  if (values.length === 0) {
    return ''
  }
  const lastX = indexToX(values.length - 1, values.length, width)
  return (
    trace(values, max, width, height) +
    ` L ${px(lastX)},${px(height)}` +
    ` L 0.00,${px(height)}` +
    ' Z'
  )
}

/**
 * The `d` attribute for the stroke-only line along the curve's top edge. Same
 * points as {@link areaPath}, without the closure.
 */
export function linePath(
  values: readonly number[],
  max: number,
  width: number,
  height: number,
): string {
  return values.length === 0 ? '' : trace(values, max, width, height)
}
