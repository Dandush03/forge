/**
 * Pure-SVG interactive charts for Vue 3.
 *
 * The counterpart of the `forge-charts` Rust crate — no canvas, no charting
 * library, no CSS framework. Used by `@dandush03/jobs-vue`, independent of it.
 *
 * **Ported behaviour for behaviour, not shape for shape.** The tests assert the
 * same cases as the Rust's own, including whole SVG path strings, because two
 * charts are homologous when they draw the same picture from the same data —
 * not when they merely look similar.
 */
export { valueToY, yToValue, indexToX } from './scale'
export { areaPath, linePath } from './path'
export { niceYTicks, niceYTicksCapped, padYMax, selectXIndices, Y_HEADROOM } from './axis'
export {
  commitDrag,
  offsetToOriginal,
  panZoom,
  seekZoom,
  zoomIsEmpty,
  zoomLength,
  MIN_ZOOM_SPAN,
  PAN_OVERLAP,
} from './zoom'
export type { PanDirection, ZoomRange } from './zoom'
export { pixelToIndex } from './hover'
export type { HoverState } from './hover'
export { areaSeries } from './series'
export type { Series, SeriesKind } from './series'
export { default as AreaChart } from './AreaChart.vue'
export { default as ChartIcon } from './ChartIcon.vue'
export type { IconName } from './ChartIcon.vue'
export { default as ChartTooltip } from './ChartTooltip.vue'
export { default as TimeRange } from './TimeRange.vue'
export type { Period } from './TimeRange.vue'
export { default as WindowControls } from './WindowControls.vue'
export type { TooltipRow } from './ChartTooltip.vue'
export { bodyLayout, VIEW_W, VIEW_H, MAX_X_LABELS, TOOLTIP_FLIP_FRACTION } from './layout'
export type { BodyLayout, YTick, XTick, SeriesPaths, DotPos, YFormat, PlotRect } from './layout'
export { buildModel, filterHidden, sliceModel, formatYTick } from './model'
export type { RenderModel, SeriesValues } from './model'
export { isHexColor, softenHex, rootStyle } from './color'
export { sharedIndex } from './shared'
export type { SharedIndex } from './shared'
