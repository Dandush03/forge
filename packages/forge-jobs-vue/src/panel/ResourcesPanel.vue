<script setup lang="ts">
/**
 * Per-worker CPU, memory and disk, one line per live worker.
 *
 * Ported from `forge-jobs-ui::resources`. Its own section rather than part of the
 * per-queue metrics because resources are per **process**: on a single-process
 * host that is one line, and against a shared cluster backend it is one per worker.
 *
 * Collapsed by default, and **the poll only runs while it is open** — five charts
 * of per-host rollup is real work to ask a backend for every five seconds when
 * nobody is looking at it.
 */
import { ChartIcon, TimeRange, WindowControls, sharedIndex } from '@dandush03/charts-vue'
import { computed, ref, watch } from 'vue'

import type { ResourceBucket, ResourceHostSeries } from '../api/generated'
import { useQueueClient } from './context'
import { formatBytes, formatPercent } from './format'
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
    return client.resourceSeries({ from: asked.from, to: asked.to, bucket_secs: asked.bucketSecs })
  },
  { paused: collapsed, intervalMs: POLL_MS },
)

watch(period.spec, () => {
  section.reset()
  void refresh()
})

const series = computed<ResourceHostSeries[]>(() => data.value ?? [])
const workers = computed(() => workerOrder(series.value))

/** The merged rows for one metric of the resource bucket. */
function rowsFor(pick: (b: ResourceBucket) => number) {
  return section.slice(mergeOverlay(series.value, workers.value, (b) => b.at, pick))
}

const cpu = computed(() => rowsFor((b) => b.cpu_pct))
const rss = computed(() => rowsFor((b) => b.rss_bytes))
const diskRead = computed(() => rowsFor((b) => b.disk_read_bytes))
const diskWrite = computed(() => rowsFor((b) => b.disk_write_bytes))
const diskUsed = computed(() => rowsFor((b) => b.disk_used_pct))

/**
 * How many logical cores the browser reports.
 *
 * The same number the host sampler normalised against, so the CPU axis means "% of
 * this box" rather than "% of one core". `1` when the runtime will not say.
 */
const cores = computed(() => navigator.hardwareConcurrency || 1)
</script>

<template>
  <section class="queue-perqueue">
    <header class="queue-perqueue-head" @click="collapsed = !collapsed">
      <!-- One glyph; `panel.css` turns it a quarter turn while the body is absent. -->
      <button class="queue-perqueue-toggle" type="button" :aria-expanded="!collapsed">
        <ChartIcon name="chevron-down" :size="14" />
      </button>
      <h3>Resources</h3>
      <span class="queue-metrics-sub">
        per worker · CPU normalized to % of {{ cores }} cores · click to expand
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

    <div v-if="error" class="queue-panel-err">Resources: {{ error }}</div>

    <div v-if="!collapsed" class="queue-perqueue-body queue-section-grid queue-section-grid-3">
      <OverlayCard
        label="CPU %"
        :workers="workers"
        :data="cpu"
        :y-format="formatPercent"
        :value-format="pctValue"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Memory (RSS)"
        :workers="workers"
        :data="rss"
        :y-format="formatBytes"
        :value-format="formatBytes"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Disk read (per min)"
        :workers="workers"
        :data="diskRead"
        :y-format="formatBytes"
        :value-format="formatBytes"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Disk write (per min)"
        :workers="workers"
        :data="diskWrite"
        :y-format="formatBytes"
        :value-format="formatBytes"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
      <OverlayCard
        label="Disk space used"
        :workers="workers"
        :data="diskUsed"
        :y-format="formatPercent"
        :value-format="pctValue"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
    </div>
  </section>
</template>
