/**
 * Axis tick selection. Round numbers for the Y axis, and a sparse-but-meaningful
 * subset of X labels when the data is denser than the label space.
 *
 * Ported from `forge-charts::axis`, including the ladder-climbing in
 * {@link niceYTicksCapped} — which exists because of a real defect, not tidiness.
 */

/** The 1/2/5×10ⁿ ladder, as a step for a given magnitude. */
function pickNiceStep(max: number, targetSteps: number): number {
  const rawStep = max / targetSteps
  const magnitude = 10 ** Math.floor(Math.log10(rawStep))
  const normalized = rawStep / magnitude
  const nice = normalized < 1.5 ? 1 : normalized < 3.5 ? 2 : normalized < 7.5 ? 5 : 10
  return nice * magnitude
}

/** The next coarser step: 1→2→5→10→20→50→100… */
function nextStepOnLadder(step: number): number {
  const magnitude = 10 ** Math.floor(Math.log10(step))
  const normalized = step / magnitude
  // Only ever 1, 2 or 5: every step comes from the ladder, and a step of 10×m
  // normalises to 1 against its own magnitude. The Rust carries a fourth arm for
  // `>= 7.5` that nothing can reach, so it is not reproduced here — an untestable
  // branch is either dead code or a guard nobody has checked.
  const next = normalized < 1.5 ? 2 : normalized < 3.5 ? 5 : 10
  return next * magnitude
}

/** `[0, step, 2·step, …]` up to the first tick at or above `max`. */
function buildTicks(max: number, step: number): number[] {
  const magnitude = 10 ** Math.floor(Math.log10(step))
  const ticks: number[] = []
  let v = 0
  for (;;) {
    ticks.push(roundTo(v, magnitude / 10))
    if (v >= max) {
      return ticks
    }
    v += step
  }
}

/** Snap to the step's own precision, killing the fuzz that repeated adding leaves. */
function roundTo(v: number, step: number): number {
  // No zero guard: the only caller passes `magnitude / 10`, which is always
  // positive. The Rust's guard is unreachable for the same reason.
  return Math.round(v / step) * step
}

/**
 * Round Y-axis ticks covering `[0, max]`, capped at `maxTicks`.
 *
 * **The cap is not cosmetic.** A near-idle CPU axis at `max ≈ 0.4` emits nine
 * ticks at the default spacing; on a mini-chart they stack on top of each other
 * and, after a sub-1% formatter, collapse into visual duplicates like
 * `0.1%, 0.1%, 0.1%`. So the algorithm picks a step from the ladder and then
 * **climbs** it until the count fits.
 *
 * `max <= 0` returns `[0, 1]` so an all-zero chart still draws a baseline and one
 * line above it, rather than collapsing the axis.
 */
export function niceYTicksCapped(max: number, maxTicks: number): number[] {
  if (max <= 0) {
    return [0, 1]
  }
  const cap = Math.max(maxTicks, 2)
  // One fewer step than ticks: the ticks include 0 and the at-or-above-max bound.
  const targetSteps = Math.max(cap - 1, 1)
  let step = pickNiceStep(max, targetSteps)
  let ticks = buildTicks(max, step)
  while (ticks.length > cap) {
    step = nextStepOnLadder(step)
    ticks = buildTicks(max, step)
    // Even a huge step leaves 0 and the boundary, so this terminates.
    if (ticks.length <= 2) {
      break
    }
  }
  return ticks
}

/** Round Y-axis ticks at the default cap of 6 — suitable for charts ≥ ~240px tall. */
export function niceYTicks(max: number): number[] {
  return niceYTicksCapped(max, 6)
}

/**
 * Headroom applied to a raw Y maximum before ticks and scale are generated.
 *
 * Without it a data point equal to its own top tick touches the top of the plot.
 */
export const Y_HEADROOM = 1.1

/**
 * Inflate a raw Y maximum so the chart leaves headroom above the data.
 *
 * Used by the tick generator *and* the value-to-pixel scale, so the two stay in
 * step. `rawMax <= 0` is left alone so {@link niceYTicks} still emits its `[0, 1]`
 * fallback for all-zero data.
 */
export function padYMax(rawMax: number): number {
  return rawMax <= 0 ? rawMax : rawMax * Y_HEADROOM
}

/**
 * Which X-axis label indices to render. Keeps both endpoints, targets at most
 * `maxShown`, and strides evenly between them.
 *
 * - 7 labels, maxShown 7 → `[0, 1, 2, 3, 4, 5, 6]`
 * - 30 labels, maxShown 6 → `[0, 6, 12, 18, 24, 29]`
 * - 1 label → `[0]`
 */
export function selectXIndices(nLabels: number, maxShown: number): number[] {
  if (nLabels === 0) {
    return []
  }
  if (nLabels === 1) {
    return [0]
  }
  if (maxShown <= 1) {
    return [0, nLabels - 1]
  }
  if (nLabels <= maxShown) {
    return Array.from({ length: nLabels }, (_, i) => i)
  }
  const stride = Math.max(Math.ceil((nLabels - 1) / (maxShown - 1)), 1)
  const out: number[] = []
  for (let i = 0; i < nLabels; i += stride) {
    out.push(i)
  }
  // The axis must end where the data does. Appending the final index is not always the way to get
  // there: when the stride leaves it within half a stride of the one before, the two labels land
  // on top of each other — `16:4652` in a mini-chart. Moving the last tick out to the end instead
  // gives a slightly long final gap, which reads fine, rather than two overlapping labels, which
  // does not.
  const last = nLabels - 1
  const tail = out[out.length - 1]
  if (tail !== undefined && tail !== last) {
    if ((last - tail) * 2 <= stride) {
      out[out.length - 1] = last
    } else {
      out.push(last)
    }
  }
  return out
}
