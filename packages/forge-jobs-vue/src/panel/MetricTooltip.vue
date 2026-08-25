<script setup lang="ts">
/**
 * The tooltip card every metric chart shares: a timestamp, then one row per series
 * with its colour dot, its name, and its value.
 *
 * Ported from `forge-jobs-ui::chart_fmt::tooltip_for`. A component rather than a
 * closure factory, because in Vue the caller can just fill it in from a slot.
 *
 * **Kept separate from `@dandush03/charts-vue`'s `ChartTooltip`, which is the general one.** This adds
 * two panel-specific things: the heading is a bucket timestamp formatted at the granularity the
 * chart is drawing, and the dots wear `queue-series-*` classes, whose colours `panel.css` owns.
 * A consumer of the chart library alone should reach for `ChartTooltip`.
 */
import { BUCKET_SECS, bucketLabel } from './format'

/** One line of the card. */
export interface TipRow {
  readonly label: string
  /** The `queue-series-*` class fragment, so the dot matches the line it names. */
  readonly colorClass: string
  readonly value: string
}

const props = withDefaults(
  defineProps<{
    /** When the hovered bucket starts. */
    at: string
    rows: readonly TipRow[]
    /** Bucket granularity, which decides how precise the timestamp reads. */
    bucketSecs?: number
  }>(),
  { bucketSecs: BUCKET_SECS },
)
</script>

<template>
  <div class="charts-tooltip-card">
    <div class="charts-tooltip-date">{{ bucketLabel(props.at, props.bucketSecs) }}</div>
    <div v-for="row in rows" :key="row.label" class="charts-tooltip-row">
      <span :class="`charts-tooltip-dot queue-series-${row.colorClass}`" />
      <span class="charts-tooltip-label">{{ row.label }}</span>
      <span class="charts-tooltip-value">{{ row.value }}</span>
    </div>
  </div>
</template>
