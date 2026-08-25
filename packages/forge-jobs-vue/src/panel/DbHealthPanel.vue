<script setup lang="ts">
/**
 * Storage-backend latency, throughput and pool saturation, one line per worker.
 *
 * Ported from `forge-jobs-ui::db_health`. It answers the question an operator has
 * during a spike — is the database the bottleneck, should workers scale up or
 * down:
 *
 * - high throughput, low latency, moderate pool → healthy, room to scale up;
 * - high throughput, climbing p95, pool near 100% → saturated, scale down;
 * - low throughput and lots of idle → headroom.
 *
 * Each chart shows one representative line per worker so N workers overlay
 * legibly; the full p50/p95/p99 breakdown is a single-worker drill-down the rollup
 * still carries.
 */
import { ChartIcon, TimeRange, WindowControls, sharedIndex } from '@dandush03/charts-vue'
import { computed, ref, watch } from 'vue'

import type { DbHealthBucket, DbHealthHostSeries } from '../api/generated'
import { useQueueClient } from './context'
import { formatCount, formatMs, formatPercent } from './format'
import OverlayCard from './OverlayCard.vue'
import { useSectionWindow } from './useSectionWindow'
import { PRESETS, useTimeWindow } from './useTimeWindow'
import { mergeOverlay, pctValue, workerOrder } from './overlay'
import { usePoll } from './usePoll'

const POLL_MS = 5000

const client = useQueueClient()
const collapsed = ref(true)
/** Which period this section is showing. Its own, so opening it does not disturb the Timeline. */
const period = useTimeWindow()
const crosshair = sharedIndex()
const pinned = sharedIndex()

/**
 * The window every chart here shares, and the navigation for it.
 *
 * `useSectionWindow` rather than three copies of the same sixty lines — which is how Per-queue
 * ended up without any of it.
 */
const section = useSectionWindow(
  // The longest series, not the first: that is what `mergeOverlay` uses as its spine, so a window
  // clamped against the first host's count could slide past the rows actually drawn. It also needs
  // no fallback for "no data" — a reduce over nothing is zero.
  () => series.value.reduce((longest, one) => Math.max(longest, one.buckets.length), 0),
  () => {
    crosshair.value = null
    pinned.value = null
  },
)

const { data, error, loading, refresh } = usePoll(
  async () => {
    const asked = period.resolve()
    return client.dbSeries({ from: asked.from, to: asked.to, bucket_secs: asked.bucketSecs })
  },
  { paused: collapsed, intervalMs: POLL_MS },
)

watch(period.spec, () => {
  section.reset()
  void refresh()
})

const series = computed<DbHealthHostSeries[]>(() => data.value ?? [])
const workers = computed(() => workerOrder(series.value))

function rowsFor(pick: (b: DbHealthBucket) => number) {
  return section.slice(mergeOverlay(series.value, workers.value, (b) => b.at, pick))
}

const writeLatency = computed(() => rowsFor((b) => b.write_p95_ms))
const throughput = computed(() => rowsFor((b) => b.reads_per_min + b.writes_per_min))
const poolUsed = computed(() => rowsFor((b) => b.pool_used_pct))
const poolActive = computed(() => rowsFor((b) => b.pool_active))
</script>

<template>
  <section class="queue-perqueue">
    <header class="queue-perqueue-head" @click="collapsed = !collapsed">
      <!-- One glyph; `panel.css` turns it a quarter turn while the body is absent. -->
      <button class="queue-perqueue-toggle" type="button" :aria-expanded="!collapsed">
        <ChartIcon name="chevron-down" :size="14" />
      </button>
      <h3>DB health</h3>
      <span class="queue-metrics-sub">
        storage backend · per worker · query latency + pool saturation · click to expand
      </span>
      <!-- The header toggles the section, so its controls stop the click travelling. -->
      <div class="queue-perqueue-controls" @click.stop>
        <TimeRange
          :presets="PRESETS"
          :active="period.activePreset.value"
          :pinned="period.pinned.value"
          @pick="period.pick"
          @reset="period.reset"
        />
        <!-- Navigating inside the fetched period: step to the neighbouring window, or scrub to a
             distant one. Every chart in the section moves together. -->
        <WindowControls
          v-if="section.window.value !== null"
          :start="section.at.value.start"
          :furthest="section.at.value.furthest"
          :can-earlier="section.canPan.value.earlier"
          :can-later="section.canPan.value.later"
          @pan="section.pan"
          @seek="section.seek"
          @reset="section.reset"
        />
      </div>
    </header>

    <div v-if="error" class="queue-panel-err">DB health: {{ error }}</div>

    <div v-if="!collapsed" class="queue-perqueue-body queue-section-grid queue-section-grid-3">
      <OverlayCard
        label="Write latency (p95)"
        :workers="workers"
        :data="writeLatency"
        :y-format="formatMs"
        :value-format="formatMs"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Throughput (ops/min)"
        :workers="workers"
        :data="throughput"
        :y-format="formatCount"
        :value-format="formatCount"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <!--
        The pool charts are real on Postgres. On SQLite there is no server-side
        pool to read and the lines sit at zero — the honest answer for an embedded
        backend, rather than a chart that quietly is not there.
      -->
      <OverlayCard
        label="Pool saturation"
        :workers="workers"
        :data="poolUsed"
        :y-format="formatPercent"
        :value-format="pctValue"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Pool in use"
        :workers="workers"
        :data="poolActive"
        :y-format="formatCount"
        :value-format="formatCount"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
    </div>
  </section>
</template>
