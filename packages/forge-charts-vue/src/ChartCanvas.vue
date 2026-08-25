<script setup lang="ts">
/**
 * The SVG itself: gradients, gridlines, the filled areas and their strokes, and
 * the drag band painted over them.
 *
 * Presentational — no state, no events. Everything it draws was computed by
 * {@link bodyLayout}, which is what makes the chart's arithmetic testable without
 * a DOM.
 */
import type { BodyLayout, ZoomBand } from './layout'
import { VIEW_H, VIEW_W } from './layout'

defineProps<{
  layout: BodyLayout
  /** The in-progress drag selection, or `null` when nothing is being dragged. */
  band: ZoomBand | null
}>()
</script>

<template>
  <svg class="charts-svg" :viewBox="layout.viewBox" preserveAspectRatio="none">
    <defs>
      <linearGradient
        v-for="sp in layout.seriesPaths"
        :id="`charts-grad-${sp.colorClass}`"
        :key="sp.colorClass"
        :class="`charts-gradient charts-series-${sp.colorClass}`"
        x1="0"
        y1="0"
        x2="0"
        y2="1"
      >
        <stop offset="0%" class="charts-gradient-top" />
        <stop offset="100%" class="charts-gradient-bottom" />
      </linearGradient>
    </defs>
    <g class="charts-grid">
      <line
        v-for="t in layout.yGrid"
        :key="t.y"
        class="charts-grid-line"
        x1="0"
        :x2="VIEW_W"
        :y1="t.y"
        :y2="t.y"
      />
    </g>
    <g class="charts-series-group">
      <g v-for="sp in layout.seriesPaths" :key="sp.colorClass" class="charts-series-paths">
        <path
          :class="`charts-area charts-series-${sp.colorClass}`"
          :d="sp.areaD"
          :fill="`url(#charts-grad-${sp.colorClass})`"
        />
        <path :class="`charts-line charts-series-${sp.colorClass}`" :d="sp.lineD" fill="none" />
      </g>
    </g>
    <rect
      v-if="band"
      class="charts-zoom-band"
      :x="band.x"
      y="0"
      :width="band.width"
      :height="VIEW_H"
    />
  </svg>
</template>
