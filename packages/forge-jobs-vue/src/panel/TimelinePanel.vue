<script setup lang="ts">
/**
 * The timeline at the top of the panel: throughput over a chosen window, with the
 * two latency charts under it.
 *
 * Ported from `forge-jobs-ui::timeline`. Three charts, one shared crosshair and
 * one shared pin — they all read the same buckets, so a hover on any of them is
 * the same instant on all three, and a click parks it so processing latency can be
 * read against total latency at that moment.
 */
import { AreaChart, TimeRange, areaSeries, sharedIndex } from '@dandush03/charts-vue'
import { computed, ref, watch } from 'vue'

import type { TimelineBucket } from '../api/generated'
import { useQueueClient } from './context'
import { bucketLabel, formatBucketSize, formatMs } from './format'
import MetricTooltip from './MetricTooltip.vue'
import type { TipRow } from './MetricTooltip.vue'
import type { ViewSpec } from './timeline'
import {
  DEFAULT_PRESET_IDX,
  PRESETS,
  composeZoom,
  minuteResolution,
  resolveSpec,
  totals,
} from './timeline'
import { usePoll } from './usePoll'

/** The timeline polls on its own cadence; it is a chart, not a table. */
const POLL_MS = 5000

const client = useQueueClient()
const spec = ref<ViewSpec>({ kind: 'preset', index: DEFAULT_PRESET_IDX })
/** The granularity the *displayed* buckets came back at, not the one asked for. */
const shownBucketSecs = ref(resolveSpec(spec.value, Date.now()).bucketSecs)
/**
 * How long the displayed window is, so a label knows whether it needs a date.
 *
 * Declared beside its sibling and above the poll that writes it — below, it is in the temporal dead
 * zone and every fetch fails with "cannot access before initialization".
 */
const shownSpan = ref(0)

const crosshair = sharedIndex()
const pinned = sharedIndex()

const { data, error, loading, refresh } = usePoll(async () => {
  const window = resolveSpec(spec.value, Date.now())
  shownBucketSecs.value = window.bucketSecs
  shownSpan.value = (Date.parse(window.to) - Date.parse(window.from)) / 1000
  return client.timeline({ from: window.from, to: window.to, bucket_secs: window.bucketSecs })
}, { intervalMs: POLL_MS })

// A preset pick or a zoom is a new question, so ask it now rather than at the next
// tick five seconds away.
watch(spec, () => void refresh())

const buckets = computed<TimelineBucket[]>(() => data.value ?? [])
const summary = computed(() => totals(buckets.value))
const perMinute = computed(() => minuteResolution(buckets.value))
const activePreset = computed(() => (spec.value.kind === 'preset' ? spec.value.index : null))

/**
 * The four counts, one facet each.
 *
 * **Not one chart with four overlapping areas.** Past three series no hue ordering clears both the
 * colour-vision-deficiency and the normal-vision separation floors on every pair — the previous
 * red-and-amber pairing measured ΔE 7.1 for *normal* vision against a floor of 15, so it was hard
 * to read for everybody and impossible for a red-green reader. Faceting removes the problem rather
 * than mitigating it: with one series per plot, the title carries identity and colour is decoration.
 * They share the crosshair, the pin and the window, so reading across them is still one gesture.
 */
const FACETS = [
  { key: 'enqueued', name: 'Enqueued', colorClass: 'queue-enqueued' },
  { key: 'retried', name: 'Retried', colorClass: 'queue-retried' },
  { key: 'completed', name: 'Completed', colorClass: 'queue-completed' },
  { key: 'failed', name: 'Failed', colorClass: 'queue-failed' },
] as const

type FacetKey = (typeof FACETS)[number]['key']

/** One facet's series list — a single entry, so the chart draws no legend of its own. */
function facetSeries(facet: (typeof FACETS)[number]) {
  return [areaSeries(facet.name, facet.colorClass)]
}

/** One facet's y accessor. */
function facetValues(key: FacetKey) {
  return (b: TimelineBucket) => [b[key]]
}

/** What one facet totals across the window, for the number beside its name. */
function facetTotal(key: FacetKey): number {
  return summary.value[key]
}
const LATENCY_SERIES = [
  areaSeries('p99', 'queue-p99'),
  areaSeries('p95', 'queue-p95'),
  areaSeries('p50', 'queue-p50'),
]

const xLabel = (b: TimelineBucket) => bucketLabel(b.at, shownBucketSecs.value, shownSpan.value)
const processingValues = (b: TimelineBucket) => [
  b.processing_p99_ms,
  b.processing_p95_ms,
  b.processing_p50_ms,
]
const totalValues = (b: TimelineBucket) => [b.total_p99_ms, b.total_p95_ms, b.total_p50_ms]

/** A facet's tooltip: every count for the hovered instant, so one hover still answers all four. */
const countRows = (b: TimelineBucket): TipRow[] =>
  FACETS.map((f) => ({ label: f.name, colorClass: f.key, value: String(b[f.key]) }))
const latencyRows = (p50: number, p95: number, p99: number): TipRow[] => [
  { label: 'p50', colorClass: 'p50', value: formatMs(p50) },
  { label: 'p95', colorClass: 'p95', value: formatMs(p95) },
  { label: 'p99', colorClass: 'p99', value: formatMs(p99) },
]

/**
 * A window change remaps every bucket index, so a parked pin would name the wrong
 * instant. Both markers go.
 */
function retarget(next: ViewSpec): void {
  crosshair.value = null
  pinned.value = null
  spec.value = next
}

function pickPreset(index: number): void {
  retarget({ kind: 'preset', index })
}

function zoom(from: number, to: number): void {
  const pin = composeZoom(buckets.value, from, to, shownBucketSecs.value)
  if (pin !== null) {
    retarget(pin)
  }
}

/**
 * Clearing a zoom returns to the *default* preset, not to whichever one was active
 * before it. After drilling into a five-minute window, the hour the operator
 * started from is no longer obviously the one they want back.
 */
function resetZoom(): void {
  retarget({ kind: 'preset', index: DEFAULT_PRESET_IDX })
}
</script>

<template>
  <section class="queue-timeline">
    <header class="queue-timeline-head">
      <h3>Timeline</h3>
      <div class="queue-timeline-totals">
        · {{ summary.enqueued }} enqueued · {{ summary.retried }} retried ·
        {{ summary.completed }} completed · {{ summary.failed }} failed ·
        {{ formatBucketSize(shownBucketSecs) }}/bucket
        <span
          v-if="perMinute"
          class="queue-metrics-sub"
          title="Delete-on-success queues keep no per-job events: their counts and latency are per-minute totals, each shown in the bucket where its minute starts."
        >
          · delete-on-success queues at 1-minute resolution
        </span>
      </div>
      <TimeRange
        :presets="PRESETS"
        :active="activePreset"
        :pinned="spec.kind === 'pinned'"
        @pick="pickPreset"
        @reset="resetZoom"
      />
    </header>

    <div v-if="error" class="queue-panel-err">Timeline load failed: {{ error }}</div>

    <div class="queue-timeline-chart queue-facets">
      <div v-for="facet in FACETS" :key="facet.key" class="queue-facet">
        <div class="queue-facet-head">
          <span :class="`queue-facet-dot queue-series-${facet.key}`" />
          <span class="queue-facet-name">{{ facet.name }}</span>
          <span class="queue-facet-total">{{ facetTotal(facet.key) }}</span>
        </div>
        <AreaChart
          :data="buckets"
          :x-label="xLabel"
          :y-values="facetValues(facet.key)"
          :series="facetSeries(facet)"
          :height="132"
          :legend="false"
          :loading="loading"
          :crosshair="crosshair"
          :pinned="pinned"
          :on-zoom="zoom"
        >
          <template #tooltip="{ index }">
            <MetricTooltip
              :at="buckets[index]!.at"
              :rows="countRows(buckets[index]!)"
              :bucket-secs="shownBucketSecs"
            />
          </template>
        </AreaChart>
      </div>
    </div>
  </section>

  <div class="queue-metrics-row">
    <section class="queue-metrics-card">
      <header class="queue-metrics-card-head">
        <h3>Processing latency</h3>
        <span class="queue-metrics-sub">claim → finalize · p50 / p95 / p99</span>
      </header>
      <AreaChart
        class="queue-latency-chart"
        :data="buckets"
        :x-label="xLabel"
        :y-values="processingValues"
        :series="LATENCY_SERIES"
        :height="220"
        :y-format="formatMs"
        :loading="loading"
        :crosshair="crosshair"
        :pinned="pinned"
        :on-zoom="zoom"
      >
        <template #tooltip="{ index }">
          <MetricTooltip
            :at="buckets[index]!.at"
            :rows="
              latencyRows(
                buckets[index]!.processing_p50_ms,
                buckets[index]!.processing_p95_ms,
                buckets[index]!.processing_p99_ms,
              )
            "
            :bucket-secs="shownBucketSecs"
          />
        </template>
      </AreaChart>
    </section>
    <section class="queue-metrics-card">
      <header class="queue-metrics-card-head">
        <h3>Total latency</h3>
        <span class="queue-metrics-sub">enqueue → finalize · p50 / p95 / p99</span>
      </header>
      <AreaChart
        class="queue-latency-chart"
        :data="buckets"
        :x-label="xLabel"
        :y-values="totalValues"
        :series="LATENCY_SERIES"
        :height="220"
        :y-format="formatMs"
        :loading="loading"
        :crosshair="crosshair"
        :pinned="pinned"
        :on-zoom="zoom"
      >
        <template #tooltip="{ index }">
          <MetricTooltip
            :at="buckets[index]!.at"
            :rows="
              latencyRows(
                buckets[index]!.total_p50_ms,
                buckets[index]!.total_p95_ms,
                buckets[index]!.total_p99_ms,
              )
            "
            :bucket-secs="shownBucketSecs"
          />
        </template>
      </AreaChart>
    </section>
  </div>
</template>
