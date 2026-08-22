/**
 * Pure-SVG interactive charts for Vue 3.
 *
 * The counterpart of the `forge-charts` Rust crate — no canvas, no charting
 * library, no CSS framework. Used by `@forge/jobs-vue`, independent of it.
 *
 * **Ported behaviour for behaviour, not shape for shape.** The tests assert the
 * same cases as the Rust's own, including whole SVG path strings, because two
 * charts are homologous when they draw the same picture from the same data —
 * not when they merely look similar.
 */
export { valueToY, yToValue, indexToX } from './scale'
export { areaPath, linePath } from './path'
export { niceYTicks, niceYTicksCapped, padYMax, selectXIndices, Y_HEADROOM } from './axis'
export { commitDrag, offsetToOriginal, zoomIsEmpty, zoomLength, MIN_ZOOM_SPAN } from './zoom'
export type { ZoomRange } from './zoom'
export { pixelToIndex } from './hover'
export type { HoverState } from './hover'
export { areaSeries } from './series'
export type { Series, SeriesKind } from './series'
