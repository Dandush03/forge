<script setup lang="ts">
/**
 * One overlay chart: a line per worker, a legend keyed by worker name, and an
 * expand button.
 *
 * Ported from `forge-jobs-ui::overlay::OverlayCard`. The expand affordance is not
 * decoration — three cards across a row leaves each too small to read several
 * lines, a legend and a time axis at once.
 */
import { AreaChart, areaSeries } from '@dandush03/charts-vue'
import type { SharedIndex, YFormat } from '@dandush03/charts-vue'
import { computed } from 'vue'

import ExpandableChart from './ExpandableChart.vue'
import { BUCKET_SECS, bucketLabel } from './format'
import type { OverlayBucket, WorkerMeta } from './overlay'
import { workerClass } from './overlay'

const props = defineProps<{
  label: string
  workers: readonly WorkerMeta[]
  /** Already merged by `mergeOverlay` — one value per worker per instant. */
  data: readonly OverlayBucket[]
  yFormat: YFormat
  /** Renders a tooltip value in this metric's unit. */
  valueFormat: (v: number) => string
  crosshair: SharedIndex
  pinned: SharedIndex
  /** Whether the first fetch is still in flight — a skeleton, not an empty state. */
  loading?: boolean
}>()

/**
 * A drag reports the range; it does not slice.
 *
 * Handing `onZoom` up makes this a *controlled* chart. Without it each card zoomed its own copy
 * while still sharing the crosshair, so one card would be showing 16:14–16:34 and its neighbours
 * the whole hour, with a shared index pointing at a different instant on each.
 */
const emit = defineEmits<{ zoom: [from: number, to: number] }>()

const series = computed(() =>
  props.workers.map((w, i) => areaSeries(w.name, workerClass(i))),
)

const xLabel = (row: OverlayBucket) => bucketLabel(row.at, BUCKET_SECS)
const yValues = (row: OverlayBucket) => [...row.vals]
</script>

<template>
  <section class="queue-metrics-card">
    <ExpandableChart :label="label">
      <template #default="{ height }">
        <AreaChart
          class="queue-perqueue-chart"
          :data="data"
          :x-label="xLabel"
          :y-values="yValues"
          :series="series"
          :height="height"
          :y-format="yFormat"
          :crosshair="crosshair"
          :pinned="pinned"
          :loading="loading === true"
          :on-zoom="(from: number, to: number) => emit('zoom', from, to)"
        >
          <template #tooltip="{ index }">
            <div v-if="data[index]" class="charts-tooltip-card">
              <div class="charts-tooltip-date">{{ bucketLabel(data[index]!.at, BUCKET_SECS) }}</div>
              <div
                v-for="(value, i) in data[index]!.vals"
                :key="i"
                class="charts-tooltip-row"
              >
                <span :class="`charts-tooltip-dot charts-series-${workerClass(i)}`" />
                <!-- `vals` is built by mapping over `workers`, so the indices cannot diverge. -->
                <span class="charts-tooltip-label">{{ workers[i]!.name }}</span>
                <span class="charts-tooltip-value">{{ valueFormat(value) }}</span>
              </div>
            </div>
          </template>
        </AreaChart>
      </template>
    </ExpandableChart>
  </section>
</template>
