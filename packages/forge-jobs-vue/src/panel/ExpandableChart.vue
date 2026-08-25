<script setup lang="ts">
/**
 * A titled chart with an expand-to-modal button.
 *
 * Ported from `forge-jobs-ui::chart_card`. Chart-agnostic: the caller fills the
 * default slot, which receives the plot height to render at — once inline, and
 * again taller inside the modal.
 *
 * Rendered in place rather than teleported to `<body>`, so the modal keeps the
 * host's theme variables; `--bg-elev` and `--border` are scoped to the panel
 * container, and a teleported copy would come out unstyled. The z-index in
 * `panel.css` is what clears the host's own nav.
 */
import { ChartIcon } from '@dandush03/charts-vue'
import { ref } from 'vue'

defineProps<{ label: string }>()

defineSlots<{
  /** The chart, at `height` pixels. */
  default: (props: { height: number }) => unknown
}>()

/** Inline plot height. The cards are a scan view, not a reading view. */
const COMPACT = 180
/** Used when the viewport height cannot be read — off-DOM, mainly. */
const MODAL_FALLBACK = 520
/** How much of the viewport the modal's plot takes; the rest is its chrome. */
const MODAL_FRACTION = 0.78

const open = ref(false)

/**
 * The modal's plot height in pixels.
 *
 * Resolved here rather than left as a CSS unit because the chart's `height` prop
 * feeds the SVG layout maths — including how many y ticks fit — and a `vh` means
 * nothing to it.
 */
function modalHeight(): number {
  const h = Math.floor(window.innerHeight * MODAL_FRACTION)
  return h > 0 ? h : MODAL_FALLBACK
}
</script>

<template>
  <div class="queue-chart-headrow">
    <div class="queue-metrics-label">{{ label }}</div>
    <button
      class="queue-chart-expand"
      type="button"
      title="Open chart in a larger view"
      @click="open = true"
    >
      <ChartIcon name="expand" />
    </button>
  </div>
  <slot :height="COMPACT" />
  <template v-if="open">
    <div class="queue-chart-scrim" @click="open = false" />
    <div class="queue-chart-modal" role="dialog" aria-modal="true">
      <div class="queue-chart-modal-head">
        <div class="queue-metrics-label">{{ label }}</div>
        <button
          class="queue-chart-modal-close"
          type="button"
          title="Close"
          @click="open = false"
        >
          <ChartIcon name="close" :size="18" />
        </button>
      </div>
      <slot :height="modalHeight()" />
    </div>
  </template>
</template>
