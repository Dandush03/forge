<script setup lang="ts">
/**
 * The plot area: the SVG, the axes around it, the crosshair and dot overlays, the
 * tooltip cards, and every mouse interaction.
 *
 * Ported from `forge-charts::chart::view_chart_body`. It owns only what is private
 * to one chart — the cursor's position and an in-progress drag. The live index,
 * the pin and the committed zoom belong to {@link AreaChart}, which may be sharing
 * them with sibling charts, so they arrive as props and leave as events.
 */
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'

import ChartCanvas from './ChartCanvas.vue'
import WindowControls from './WindowControls.vue'
import { pixelToIndex } from './hover'
import type { BodyLayout, PlotRect } from './layout'
import {
  VIEW_W,
  crosshairStyle,
  labelBudget,
  longestLabel,
  xTicksFor,
  dotStyle,
  dotsAt,
  pinnedTooltipStyle,
  tooltipStyle,
  xTickStyle,
  yTickStyle,
  zoomBand,
} from './layout'
import { indexToX } from './scale'
import { commitDrag } from './zoom'

const props = defineProps<{
  layout: BodyLayout
  /** Where this window starts in original-index space, so events report it. */
  fromOffset: number
  /** The index the cursor is over, on this chart or a sibling sharing the hover. */
  liveIndex: number | null
  /** The pinned index, or `null`. Always `null` when {@link pinEnabled} is false. */
  pinnedIndex: number | null
  /** Whether a plain click parks a crosshair. Off unless the consumer shares a pin. */
  pinEnabled: boolean
  /** Whether the consumer filled the tooltip slot. No slot, no card. */
  hasTooltip: boolean
  /** Whether a zoom is committed, which is what the reset pill is for. */
  zoomed: boolean
  /**
   * Whether the window can still move that way.
   *
   * Passed in rather than worked out here: this component only ever sees the *displayed* slice, and
   * whether there is more data beyond it is a question only the owner of the whole series can
   * answer.
   */
  canPanEarlier: boolean
  canPanLater: boolean
  /** Where the window starts in the whole series, and how far it can start. Both `0` when not zoomed. */
  windowStart: number
  windowFurthest: number
}>()

const emit = defineEmits<{
  live: [index: number | null]
  pin: [index: number | null]
  zoom: [from: number, to: number]
  pan: [direction: 'earlier' | 'later']
  /** Put the window at this start index. */
  seek: [fromIndex: number]
  reset: []
}>()

/**
 * Where the cursor is: the index it resolved to, the client point that produced it,
 * and the plot's box at that moment. Private to this chart.
 *
 * The box is captured with the event rather than read again when the tooltip
 * renders. Reading it later means reading it after a resize or a scroll the cursor
 * never saw, which puts the card somewhere the pointer is not.
 */
const hover = ref<{ index: number; clientX: number; clientY: number; rect: PlotRect } | null>(null)
const dragStart = ref<number | null>(null)
const dragEnd = ref<number | null>(null)

/**
 * How wide the plot actually is, watched.
 *
 * The viewBox is a fixed 800 units stretched by CSS, so the chart cannot infer its own width — and
 * the number of x labels that fit depends on nothing else. Observed rather than measured once: this
 * has to survive a phone rotating, a foldable opening, and a collapsed panel expanding, none of
 * which fire a window resize.
 */
const plotWidth = ref(0)
const plot = ref<HTMLElement | null>(null)
let observer: ResizeObserver | null = null

/**
 * `onMounted`, not a watcher on the ref.
 *
 * The plot element is rendered unconditionally, so it exists from mount to unmount and is never
 * replaced — watching for it to change would be watching for something that cannot happen.
 */
onMounted(() => {
  observer = new ResizeObserver(([entry]) => {
    plotWidth.value = entry?.contentRect.width ?? 0
  })
  // Asserted rather than checked: this component's template renders the plot unconditionally, so
  // by `onMounted` it is there. An empty chart never mounts this component at all.
  observer.observe(plot.value!)
})

onBeforeUnmount(() => observer?.disconnect())

const xTicks = computed(() =>
  xTicksFor(
    props.layout.labels,
    labelBudget(plotWidth.value, longestLabel(props.layout.labels)),
  ),
)

/**
 * The data index under a mouse event, with the point and the box it came from.
 *
 * Measured off `currentTarget` — the plot element the handler is bound to — rather
 * than a template ref, so there is no "the element is not there" case to handle.
 * During dispatch it is always there.
 */
function resolve(event: MouseEvent): { index: number; clientX: number; clientY: number; rect: PlotRect } {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  return {
    index: pixelToIndex(event.clientX, rect.left, rect.width, props.layout.nPoints),
    clientX: event.clientX,
    clientY: event.clientY,
    rect,
  }
}

function onMousemove(event: MouseEvent): void {
  const at = resolve(event)
  hover.value = at
  emit('live', at.index)
  if (dragStart.value !== null) {
    dragEnd.value = at.index
  }
}

function onMousedown(event: MouseEvent): void {
  if (event.button !== 0) {
    return
  }
  dragStart.value = resolve(event).index
  dragEnd.value = dragStart.value
}

/**
 * End a drag.
 *
 * {@link commitDrag} decides which it was: anything it refuses as too short — a
 * press and release on one point, most of all — is a **click**, and toggles the
 * pin. Anything it accepts commits a zoom, and drops the pin with it, because a
 * zoom changes what each index means and a pin parked in the old window would then
 * name the wrong instant.
 */
function onMouseup(event: MouseEvent): void {
  const start = dragStart.value
  if (start === null) {
    return
  }
  dragStart.value = null
  dragEnd.value = null
  const range = commitDrag(start, resolve(event).index, props.layout.nPoints)
  if (range === null) {
    if (props.pinEnabled) {
      emit('pin', props.pinnedIndex === start ? null : start)
    }
    return
  }
  emit('live', null)
  if (props.pinEnabled) {
    emit('pin', null)
  }
  // Cleared so a dot does not linger on a now-stale display index while the new
  // slice renders.
  hover.value = null
  emit('zoom', props.fromOffset + range.fromIndex, props.fromOffset + range.toIndex)
}

function onMouseleave(): void {
  hover.value = null
  dragStart.value = null
  dragEnd.value = null
  emit('live', null)
}

const band = computed(() =>
  dragStart.value === null || dragEnd.value === null
    ? null
    : zoomBand(dragStart.value, dragEnd.value, props.layout.nPoints),
)

const liveDots = computed(() =>
  props.liveIndex === null
    ? null
    : dotsAt(props.liveIndex, props.layout.series, props.layout.yMax, props.layout.nPoints),
)
const pinnedDots = computed(() =>
  props.pinnedIndex === null
    ? null
    : dotsAt(props.pinnedIndex, props.layout.series, props.layout.yMax, props.layout.nPoints),
)

/** The live tooltip, positioned against the box the cursor was measured in. */
const liveTip = computed(() => {
  const h = hover.value
  return h === null || !props.hasTooltip
    ? null
    : { style: tooltipStyle(h.rect, h.clientX, h.clientY), index: props.fromOffset + h.index }
})

const pinnedTip = computed(() =>
  props.pinnedIndex === null || !props.hasTooltip
    ? null
    : {
        style: pinnedTooltipStyle(props.pinnedIndex, props.layout.nPoints),
        index: props.fromOffset + props.pinnedIndex,
      },
)
</script>

<template>
  <div class="charts-plot">
    <div class="charts-y-axis">
      <!--
        The inner scale matches the SVG's height so a tick's `top:%` maps to the
        plot's top..baseline rather than the whole column — which would drop the
        zero tick past the baseline and push the top one into the legend.
      -->
      <div class="charts-y-axis-scale">
        <div
          v-for="t in layout.yGrid"
          :key="t.y"
          class="charts-y-tick"
          :style="yTickStyle(t.y, layout.yGrid)"
        >
          {{ t.label }}
        </div>
      </div>
    </div>
    <div
      ref="plot"
      class="charts-plot-area"
      @mousemove="onMousemove"
      @mousedown="onMousedown"
      @mouseup="onMouseup"
      @mouseleave="onMouseleave"
    >
      <ChartCanvas :layout="layout" :band="band" />
      <!--
        The crosshairs are HTML in an overlay, not SVG lines. The series group
        carries a transform for its rise animation, which in WebKit forms a
        stacking context that paints over sibling lines — an in-SVG crosshair
        vanishes behind a tall spike.
      -->
      <div class="charts-crosshair-overlay">
        <div
          v-if="pinnedIndex !== null"
          class="charts-crosshair charts-crosshair-pinned"
          :style="crosshairStyle(indexToX(pinnedIndex, layout.nPoints, VIEW_W))"
        />
        <div
          v-if="liveIndex !== null"
          class="charts-crosshair"
          :style="crosshairStyle(indexToX(liveIndex, layout.nPoints, VIEW_W))"
        />
      </div>
      <div class="charts-dots-overlay">
        <div
          v-for="(d, i) in pinnedDots ?? []"
          :key="`p-${i}`"
          :class="`charts-dot charts-series-${d.colorClass}`"
          :style="dotStyle(d)"
        />
      </div>
      <div class="charts-dots-overlay">
        <div
          v-for="(d, i) in liveDots ?? []"
          :key="`l-${i}`"
          :class="`charts-dot charts-series-${d.colorClass}`"
          :style="dotStyle(d)"
        />
      </div>
      <div class="charts-x-axis">
        <div v-for="t in xTicks" :key="t.x" class="charts-x-tick" :style="xTickStyle(t.x)">
          {{ t.label }}
        </div>
      </div>
      <div v-if="pinnedTip" class="charts-tooltip charts-tooltip-pinned" :style="pinnedTip.style">
        <slot name="tooltip" :index="pinnedTip.index" />
      </div>
      <div v-if="liveTip" class="charts-tooltip" :style="liveTip.style">
        <slot name="tooltip" :index="liveTip.index" />
      </div>
      <!--
        Zoomed in, you need to be able to move — a chart that only narrows makes you reset and
        start again to see the next stretch. The arrows step by most of a window, keeping an
        overlap so nothing falls between two views.
      -->
      <WindowControls
        v-if="zoomed"
        class="charts-window-overlay"
        :start="windowStart"
        :furthest="windowFurthest"
        :can-earlier="canPanEarlier"
        :can-later="canPanLater"
        @pan="emit('pan', $event)"
        @seek="emit('seek', $event)"
        @reset="emit('reset')"
      />
    </div>
  </div>
</template>
