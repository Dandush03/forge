<script setup lang="ts">
/**
 * One queue's three mini-charts: processing latency, total latency, throughput.
 *
 * Ported from `forge-jobs-ui::per_queue`'s `queue_row`. Split into its own
 * component so the panel above it is a list and nothing else.
 */
import { AreaChart, areaSeries } from '@dandush03/charts-vue'
import type { SharedIndex } from '@dandush03/charts-vue'

import type { MetricSeriesBucket } from '../api/generated'
import ExpandableChart from './ExpandableChart.vue'
import { BUCKET_SECS, bucketLabel, formatMs } from './format'
import MetricTooltip from './MetricTooltip.vue'
import type { TipRow } from './MetricTooltip.vue'

const props = defineProps<{
  name: string
  buckets: readonly MetricSeriesBucket[]
  crosshair: SharedIndex
  pinned: SharedIndex
  /** Whether the first fetch is still in flight — a skeleton, not an empty state. */
  loading?: boolean
}>()

/**
 * A drag reports the range; it does not slice.
 *
 * Without this each of a card's three charts zoomed its own copy while still sharing the crosshair,
 * so the same index meant a different instant on each — and a card could disagree with the card
 * below it. The section owns one window for all of them.
 */
const emit = defineEmits<{ zoom: [from: number, to: number] }>()

const LATENCY_SERIES = [
  areaSeries('p99', 'queue-p99'),
  areaSeries('p95', 'queue-p95'),
  areaSeries('p50', 'queue-p50'),
]
const THROUGHPUT_SERIES = [
  areaSeries('Enqueued', 'queue-enqueued'),
  areaSeries('Completed', 'queue-completed'),
  areaSeries('Failed', 'queue-failed'),
]

const xLabel = (b: MetricSeriesBucket) => bucketLabel(b.at, BUCKET_SECS)
const procValues = (b: MetricSeriesBucket) => [b.proc_p99_ms, b.proc_p95_ms, b.proc_p50_ms]
const totalValues = (b: MetricSeriesBucket) => [b.total_p99_ms, b.total_p95_ms, b.total_p50_ms]
const throughputValues = (b: MetricSeriesBucket) => [b.enqueued, b.completed, b.failed]

const procRows = (b: MetricSeriesBucket): TipRow[] => [
  { label: 'p50', colorClass: 'p50', value: formatMs(b.proc_p50_ms) },
  { label: 'p95', colorClass: 'p95', value: formatMs(b.proc_p95_ms) },
  { label: 'p99', colorClass: 'p99', value: formatMs(b.proc_p99_ms) },
]
const totalRows = (b: MetricSeriesBucket): TipRow[] => [
  { label: 'p50', colorClass: 'p50', value: formatMs(b.total_p50_ms) },
  { label: 'p95', colorClass: 'p95', value: formatMs(b.total_p95_ms) },
  { label: 'p99', colorClass: 'p99', value: formatMs(b.total_p99_ms) },
]
const throughputRows = (b: MetricSeriesBucket): TipRow[] => [
  { label: 'Enqueued', colorClass: 'enqueued', value: String(b.enqueued) },
  { label: 'Completed', colorClass: 'completed', value: String(b.completed) },
  { label: 'Failed', colorClass: 'failed', value: String(b.failed) },
]

/** The three charts, as data rather than as three near-identical blocks of markup. */
const CHARTS = [
  { label: 'Processing latency', values: procValues, series: LATENCY_SERIES, rows: procRows, ms: true },
  { label: 'Total latency', values: totalValues, series: LATENCY_SERIES, rows: totalRows, ms: true },
  {
    label: 'Throughput',
    values: throughputValues,
    series: THROUGHPUT_SERIES,
    rows: throughputRows,
    ms: false,
  },
] as const
</script>

<template>
  <section class="queue-metrics-card">
    <header class="queue-metrics-card-head">
      <h3>{{ props.name }}</h3>
    </header>
    <div class="queue-perqueue-charts">
      <div v-for="chart in CHARTS" :key="chart.label">
        <ExpandableChart :label="chart.label">
          <template #default="{ height }">
            <AreaChart
              class="queue-perqueue-chart"
              :data="buckets"
              :x-label="xLabel"
              :y-values="chart.values"
              :series="chart.series"
              :height="height"
              :legend="false"
              :y-format="chart.ms ? formatMs : null"
              :crosshair="crosshair"
              :pinned="pinned"
              :loading="loading === true"
              :on-zoom="(from: number, to: number) => emit('zoom', from, to)"
            >
              <template #tooltip="{ index }">
                <MetricTooltip
                  :at="buckets[index]!.at"
                  :rows="chart.rows(buckets[index]!)"
                />
              </template>
            </AreaChart>
          </template>
        </ExpandableChart>
      </div>
    </div>
  </section>
</template>
