<script setup lang="ts" generic="T">
/**
 * Interactive area chart: filled series, axes, a legend, a crosshair that tracks
 * the cursor, per-series dots, a consumer-supplied tooltip, and drag-to-zoom with
 * a reset pill.
 *
 * The Vue counterpart of `forge_charts::AreaChart`. Same maths, same class names,
 * same stylesheet — a project on either stack draws the same picture.
 */
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'

import ChartBody from './ChartBody.vue'
import ChartIcon from './ChartIcon.vue'
import ChartLegend from './ChartLegend.vue'
import { rootStyle } from './color'
import type { YFormat } from './layout'
import { bodyLayout } from './layout'
import { buildModel, filterHidden, sliceModel } from './model'
import type { Series } from './series'
import type { SharedIndex } from './shared'
import type { PanDirection, ZoomRange } from './zoom'
import { panZoom, seekZoom, zoomLength } from './zoom'

const props = withDefaults(
  defineProps<{
    /** One element per X tick. Order is preserved; nothing is sorted. */
    data: readonly T[]
    /** The X-axis label for one row. */
    xLabel: (row: T) => string
    /** One value per declared series, in the same order as {@link series}. */
    yValues: (row: T) => number[]
    /** Series metadata. Its length is how many areas are plotted. */
    series: readonly Series[]
    /** Outer height in CSS pixels. */
    height?: number
    /** Show the legend strip. */
    legend?: boolean
    /**
     * Whether the first load is still in flight.
     *
     * Distinct from having no data: "nothing yet" and "nothing at all" are different answers, and
     * showing the empty state while a request is running tells the reader the wrong one.
     */
    loading?: boolean
    /**
     * Y-tick formatter. Without one, ticks render as plain numbers; with one, the
     * axis can read in real units, so a raw `6000000` shows as `1h 40m`.
     */
    yFormat?: YFormat | null
    /**
     * Switches drag-to-zoom to **controlled** mode.
     *
     * A prop rather than an emit, deliberately: its presence is the mode. With it
     * set the chart reports the committed range and does not slice — the consumer
     * refetches a narrower window and pushes it back through `data`. Without it,
     * the chart slices its own copy. An emit cannot express that, because a
     * component cannot see whether anybody is listening.
     */
    onZoom?: ((from: number, to: number) => void) | null
    /**
     * A shared live-hover index, from `sharedIndex()`. Hand the **same** one to
     * several charts and hovering any of them moves the crosshair on all; they must
     * share an identical x-domain for that to mean anything. Omit for a private
     * hover.
     */
    crosshair?: SharedIndex | null
    /**
     * A shared pinned index, from `sharedIndex()`. When present, a plain click parks
     * a crosshair that survives the cursor leaving, so sibling charts keep showing
     * the same point. Omit to disable click-to-pin.
     */
    pinned?: SharedIndex | null
  }>(),
  {
    height: 320,
    legend: true,
    loading: false,
    yFormat: null,
    onZoom: null,
    crosshair: null,
    pinned: null,
  },
)

const slots = defineSlots<{
  /** The tooltip card's contents, given the hovered row's original index. */
  tooltip?: (props: { index: number }) => unknown
  /** What to suggest when there is nothing to draw. The default suits a time series. */
  empty?: () => unknown
}>()

/** A private hover, used when the consumer did not share one. */
const ownLive = ref<number | null>(null)
const live = computed({
  // Not `props.crosshair?.value ?? ownLive.value`: a shared index parked at null is
  // a real state — nothing is hovered — and `??` would fall through to the private
  // one instead of reporting it.
  get: () => (props.crosshair === null ? ownLive.value : props.crosshair.value),
  set: (v) => {
    if (props.crosshair === null) {
      ownLive.value = v
    } else {
      props.crosshair.value = v
    }
  },
})

/** The committed zoom, in original-index space. Unused in controlled mode. */
const zoom = ref<ZoomRange | null>(null)
/** `colorClass` → the hex the legend picker chose for it. */
const overrides = reactive(new Map<string, string>())
/** `colorClass` of every series a legend click has hidden. */
const hidden = reactive(new Set<string>())

const model = computed(() =>
  filterHidden(buildModel(props.data, props.xLabel, props.yValues, props.series), hidden),
)
const displayed = computed(() => sliceModel(model.value, zoom.value))
const layout = computed(() => bodyLayout(displayed.value, props.yFormat, props.height))
const fromOffset = computed(() => zoom.value?.fromIndex ?? 0)

/** How many points there are in total — what a window is moving within. */
const total = computed(() => model.value.labels.length)

/**
 * Whether the window can move that way.
 *
 * `panZoom` returning null is the answer, so the button's enabled state and the button's action
 * cannot disagree about whether there is anywhere to go.
 */
const canPan = computed(() => ({
  earlier: zoom.value !== null && panZoom(zoom.value, total.value, 'earlier') !== null,
  later: zoom.value !== null && panZoom(zoom.value, total.value, 'later') !== null,
}))

/** Where the window sits, and how far along it could sit. Drives the scrubber. */
const windowAt = computed(() => {
  if (zoom.value === null) {
    return { start: 0, furthest: 0 }
  }
  return {
    start: zoom.value.fromIndex,
    furthest: Math.max(total.value - zoomLength(zoom.value), 0),
  }
})

/** Put the window at a chosen start. Same two paths as a pan: report, or apply. */
function seek(fromIndex: number): void {
  if (zoom.value === null) {
    return
  }
  const moved = seekZoom(zoom.value, total.value, fromIndex)
  live.value = null
  committed(moved.fromIndex, moved.toIndex)
}

/** Move the window. Controlled mode reports the new range; uncontrolled applies it. */
function pan(direction: PanDirection): void {
  if (zoom.value === null) {
    return
  }
  const moved = panZoom(zoom.value, total.value, direction)
  if (moved === null) {
    return
  }
  live.value = null
  committed(moved.fromIndex, moved.toIndex)
}

function committed(from: number, to: number): void {
  if (props.onZoom) {
    props.onZoom(from, to)
    return
  }
  zoom.value = { fromIndex: from, toIndex: to }
}

function pin(index: number | null): void {
  if (props.pinned) {
    props.pinned.value = index
  }
}

function reset(): void {
  zoom.value = null
  live.value = null
  pin(null)
}

/**
 * A click anywhere that is not some chart's plot area drops the pin, and so does
 * Escape.
 *
 * Every chart sharing the pin installs this and every one of them tests "inside
 * **any** chart", so clicking a sibling keeps the pin while clicking the page
 * behind them dismisses it.
 */
function dismissOnOutsideClick(event: MouseEvent): void {
  if (!(event.target as Element | null)?.closest('.charts-plot-area')) {
    pin(null)
  }
}

function dismissOnEscape(event: KeyboardEvent): void {
  if (event.key === 'Escape') {
    pin(null)
  }
}

onMounted(() => {
  if (props.pinned) {
    window.addEventListener('mousedown', dismissOnOutsideClick)
    window.addEventListener('keydown', dismissOnEscape)
  }
})

onBeforeUnmount(() => {
  window.removeEventListener('mousedown', dismissOnOutsideClick)
  window.removeEventListener('keydown', dismissOnEscape)
})
</script>

<template>
  <div class="charts-root" :style="rootStyle(props.height, overrides)">
    <ChartLegend v-if="legend" :series="series" :overrides="overrides" :hidden="hidden" />
    <!--
      Three states, not two. A skeleton while the first request is in flight, a named empty state
      when it came back with nothing, and the plot otherwise. A blank rectangle for either of the
      first two reads as a chart that failed to draw.
    -->
    <div v-if="loading && displayed.empty" class="charts-skeleton" role="status" aria-live="polite">
      <span class="charts-skeleton-label">Loading…</span>
    </div>
    <div v-else-if="displayed.empty" class="charts-empty">
      <ChartIcon name="empty" :size="20" />
      <p class="charts-empty-title">Nothing in this window</p>
      <p class="charts-empty-hint">
        <slot name="empty">Try a longer period, or clear the zoom.</slot>
      </p>
    </div>
    <ChartBody
      v-else
      :layout="layout"
      :from-offset="fromOffset"
      :live-index="live"
      :pinned-index="props.pinned?.value ?? null"
      :pin-enabled="props.pinned !== null"
      :has-tooltip="slots.tooltip !== undefined"
      :zoomed="zoom !== null"
      :can-pan-earlier="canPan.earlier"
      :can-pan-later="canPan.later"
      :window-start="windowAt.start"
      :window-furthest="windowAt.furthest"
      @live="live = $event"
      @pin="pin"
      @zoom="committed"
      @pan="pan"
      @seek="seek"
      @reset="reset"
    >
      <template v-if="slots.tooltip" #tooltip="{ index }">
        <slot name="tooltip" :index="index" />
      </template>
    </ChartBody>
  </div>
</template>
