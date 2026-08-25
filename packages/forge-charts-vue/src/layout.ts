/**
 * The chart body's geometry: ticks, paths, dots, crosshairs, tooltip and drag
 * band, all as plain numbers and inline-style strings.
 *
 * Ported from `forge-charts::chart`'s `BodyLayout` and its closure builders. Every
 * function here is pure, so the whole of the chart's arithmetic is testable
 * without mounting anything — the SFC is left holding only state and events.
 */

import { niceYTicksCapped, padYMax, selectXIndices } from './axis'
import type { RenderModel, SeriesValues } from './model'
import { formatYTick } from './model'
import { areaPath, linePath } from './path'
import { indexToX, valueToY } from './scale'

/**
 * Internal SVG dimensions. The rendered size comes from CSS
 * (`.charts-svg { width: 100%; height: …px }`); the SVG stretches to it via
 * `preserveAspectRatio="none"`.
 */
export const VIEW_W = 800
/** @see {@link VIEW_W} */
export const VIEW_H = 280
/** Most X labels drawn, however wide the plot gets. */
export const MAX_X_LABELS = 7

/**
 * Pixels one character of an x label takes, at the axis font size.
 *
 * A budget in whole labels only works while every label is the same length. It was — `HH:MM`, about
 * 38px — until a seven-day view started saying `Aug 15, 13:00`, which is two and a half times
 * wider and overlapped its neighbour. So the budget counts characters.
 */
export const PX_PER_X_LABEL_CHAR = 7.2

/** Breathing room either side of a label, since the extremes anchor to their edge. */
export const X_LABEL_GAP = 16
/** Where along the plot the tooltip flips to the crosshair's left. */
export const TOOLTIP_FLIP_FRACTION = 0.65

/** A y-axis gridline: its pixel position and its label. */
export interface YTick {
  readonly y: number
  readonly label: string
}

/** An x-axis label: its pixel position and its text. */
export interface XTick {
  readonly x: number
  readonly label: string
}

/** One series, as two SVG path strings. */
export interface SeriesPaths {
  readonly colorClass: string
  readonly areaD: string
  readonly lineD: string
}

/** A hover dot in viewBox space. */
export interface DotPos {
  readonly x: number
  readonly y: number
  readonly colorClass: string
}

/** Everything derivable from a {@link RenderModel} alone. */
export interface BodyLayout {
  readonly yMax: number
  readonly yGrid: readonly YTick[]
  /**
   * The x labels, all of them. Which ones are *drawn* depends on how wide the plot turned out, so
   * that decision belongs to whoever can measure it — see {@link xTicksFor}.
   */
  readonly labels: readonly string[]
  readonly seriesPaths: readonly SeriesPaths[]
  readonly viewBox: string
  readonly nPoints: number
  readonly series: readonly SeriesValues[]
}

/** Formats a y-axis tick into its display label. */
export type YFormat = (value: number) => string

/**
 * Lay a model out.
 *
 * Two details carried over from the Rust because both were bugs there first:
 *
 * - the raw max is inflated 10% so the topmost point does not touch the edge, and
 * - `yMax` is pinned to the **topmost tick**, not to that padded max. The ladder's
 *   top tick can sit well above the data (padded 220, cap 4 → top tick 300), and
 *   scaling by the smaller number maps that tick to a negative y — its label then
 *   escapes the plot and lands on whatever is above it.
 */
export function bodyLayout(
  model: RenderModel,
  yFormat: YFormat | null,
  chartHeight: number,
): BodyLayout {
  const paddedMax = padYMax(model.yMax)
  // ~40px per label minimum, so a mini-chart does not stack them on top of
  // each other.
  const maxTicks = clamp(Math.floor(chartHeight / 40), 3, 6)
  const ticks = niceYTicksCapped(paddedMax, maxTicks)
  // Spread rather than reading the last element: the ticks ascend, so this is the
  // top one, and there is no "the array was empty" case to invent a fallback for.
  const yMax = Math.max(...ticks, paddedMax)
  const nPoints = model.labels.length
  const format = yFormat ?? formatYTick
  return {
    yMax,
    yGrid: ticks.map((t) => ({ y: valueToY(t, yMax, VIEW_H), label: format(t) })),
    labels: model.labels,
    seriesPaths: model.series.map((s) => ({
      colorClass: s.colorClass,
      areaD: areaPath(s.values, yMax, VIEW_W, VIEW_H),
      lineD: linePath(s.values, yMax, VIEW_W, VIEW_H),
    })),
    viewBox: `0 0 ${VIEW_W} ${VIEW_H}`,
    nPoints,
    series: model.series,
  }
}

/**
 * How many x labels a plot this wide can hold, given how long they are.
 *
 * `longestChars` is what makes this work for both `13:45` and `Aug 15, 13:00` — the same plot fits
 * far fewer of the second. An unmeasured plot reads as zero and gets the floor of two, which is the
 * fewest that still names both ends. Erring low is deliberate: a first frame with too few labels is
 * invisible, and one with too many is the overlap this exists to prevent.
 */
export function labelBudget(plotWidth: number, longestChars = 5): number {
  const perLabel = Math.max(longestChars, 1) * PX_PER_X_LABEL_CHAR + X_LABEL_GAP
  return clamp(Math.floor(plotWidth / perLabel), 2, MAX_X_LABELS)
}

/** The longest label in a set, in characters. */
export function longestLabel(labels: readonly string[]): number {
  return labels.reduce((longest, label) => Math.max(longest, label.length), 0)
}

/**
 * The x labels to draw, and where.
 *
 * Filtered out of the labels themselves rather than indexed back into them, which keeps every tick
 * paired with the label it was cut from.
 */
export function xTicksFor(labels: readonly string[], maxLabels: number): XTick[] {
  const shown = new Set(selectXIndices(labels.length, maxLabels))
  return labels
    .map((label, i) => ({ x: indexToX(i, labels.length, VIEW_W), label }))
    .filter((_, i) => shown.has(i))
}

/**
 * Where a y tick's label sits.
 *
 * The default rule centres a label on its gridline, which pushes half the topmost
 * one above the plot and half the bottom one below it. Those two anchor inward.
 */
export function yTickStyle(y: number, grid: readonly YTick[]): string {
  const ys = grid.map((t) => t.y)
  const shift = near(y, Math.min(...ys))
    ? 'translateY(0)'
    : near(y, Math.max(...ys))
      ? 'translateY(-100%)'
      : 'translateY(-50%)'
  return `top: ${pct(y, VIEW_H)}%; transform: ${shift};`
}

/**
 * Where an x tick's label sits. The extreme ticks anchor to their edge rather than
 * centring, which would bleed half the label past the plot.
 */
export function xTickStyle(x: number): string {
  const p = (x / VIEW_W) * 100
  if (p >= 99.5) {
    return 'right: 0; left: auto; transform: none;'
  }
  if (p <= 0.5) {
    return 'left: 0; transform: none;'
  }
  return `left: ${p.toFixed(2)}%;`
}

/** Where one hover dot sits, in percent of the plot box. */
export function dotStyle(d: DotPos): string {
  return `left: ${pct(d.x, VIEW_W)}%; top: ${pct(d.y, VIEW_H)}%;`
}

/** Where a crosshair sits. Three decimals: at 800 units wide, two visibly jitter. */
export function crosshairStyle(x: number): string {
  return `left: ${((x / VIEW_W) * 100).toFixed(3)}%;`
}

/**
 * The dots for one index, one per visible series.
 *
 * A series shorter than the index reads as zero rather than dropping its dot: the
 * area is drawn to the baseline there, and the dot belongs on it.
 */
export function dotsAt(
  index: number,
  series: readonly SeriesValues[],
  yMax: number,
  nPoints: number,
): DotPos[] {
  return series.map((s) => ({
    x: indexToX(index, nPoints, VIEW_W),
    y: valueToY(s.values[index] ?? 0, yMax, VIEW_H),
    colorClass: s.colorClass,
  }))
}

/** The translucent rectangle painted while a drag is in progress. */
export interface ZoomBand {
  readonly x: number
  readonly width: number
}

/**
 * The band between two drag indices, or `null` for a zero-width drag — a stray
 * click would otherwise flash a sliver.
 */
export function zoomBand(start: number, end: number, nPoints: number): ZoomBand | null {
  if (start === end) {
    return null
  }
  const x1 = indexToX(Math.min(start, end), nPoints, VIEW_W)
  const x2 = indexToX(Math.max(start, end), nPoints, VIEW_W)
  return { x: x1, width: Math.max(x2 - x1, 0) }
}

/** The plot's bounding box, as much of it as the tooltip maths needs. */
export interface PlotRect {
  readonly left: number
  readonly top: number
  readonly width: number
  readonly height: number
}

/**
 * Where the live tooltip card sits: beside the cursor, flipped to its left once
 * the pointer passes {@link TOOLTIP_FLIP_FRACTION} so the card stays on-screen.
 */
export function tooltipStyle(rect: PlotRect, clientX: number, clientY: number): string {
  const fracX = rect.width > 0 ? (clientX - rect.left) / rect.width : 0
  const leftPx = clientX - rect.left
  const topPx = clamp(clientY - rect.top, 8, rect.height - 8)
  if (fracX > TOOLTIP_FLIP_FRACTION) {
    return `right: ${(rect.width - leftPx + 14).toFixed(2)}px; top: ${topPx.toFixed(2)}px;`
  }
  return `left: ${(leftPx + 14).toFixed(2)}px; top: ${topPx.toFixed(2)}px;`
}

/**
 * Where the **pinned** tooltip sits. There is no cursor, so it anchors off the
 * pinned index in the chart's own percent space — which is what lets it render on
 * a sibling chart the cursor never touched.
 */
export function pinnedTooltipStyle(index: number, nPoints: number): string {
  const frac = nPoints > 1 ? indexToX(index, nPoints, VIEW_W) / VIEW_W : 0
  if (frac > TOOLTIP_FLIP_FRACTION) {
    return `right: calc(${((1 - frac) * 100).toFixed(2)}% + 14px); top: 6px;`
  }
  return `left: calc(${(frac * 100).toFixed(2)}% + 14px); top: 6px;`
}

/** A percentage of a viewBox dimension, at the precision the styles use. */
function pct(v: number, of: number): string {
  return ((v / of) * 100).toFixed(2)
}

/** Within half a pixel — the Rust's own test for "this is the edge tick". */
function near(a: number, b: number): boolean {
  return Math.abs(a - b) < 0.5
}

/** `Number.prototype.clamp` does not exist; this is it. */
function clamp(v: number, lo: number, hi: number): number {
  return Math.min(Math.max(v, lo), hi)
}
