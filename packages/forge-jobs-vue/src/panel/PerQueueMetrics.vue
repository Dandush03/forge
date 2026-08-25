<script setup lang="ts">
/**
 * Latency and throughput, per queue, over a period the operator picks.
 *
 * Ported from `forge-jobs-ui::per_queue`. Process-wide resources are a different
 * panel — these are per **queue**, and a slow queue on a healthy box is a
 * different problem from a busy box.
 *
 * Collapsed by default, and the poll only runs while it is open: this is one
 * request per registered queue, every five seconds.
 */
import { ChartIcon, TimeRange, WindowControls, sharedIndex } from '@dandush03/charts-vue'
import { computed, ref, watch } from 'vue'

import type { MetricSeriesBucket, QueueOverviewDto } from '../api/generated'
import { useQueueClient } from './context'
import PerQueueCard from './PerQueueCard.vue'
import { useSectionWindow } from './useSectionWindow'
import { PRESETS, useTimeWindow } from './useTimeWindow'
import { usePoll } from './usePoll'

const POLL_MS = 5000

const props = defineProps<{ queues: readonly QueueOverviewDto[] }>()

const client = useQueueClient()
const collapsed = ref(true)
/** Which period this section shows. Its own, like every other section's. */
const period = useTimeWindow()
/**
 * The window every chart here shares, and the navigation for it.
 *
 * `useSectionWindow` rather than three copies of the same sixty lines — which is how Per-queue
 * ended up without any of it.
 */
const crosshair = sharedIndex()
const pinned = sharedIndex()

/**
 * The window every chart here shares, and the navigation for it.
 *
 * `useSectionWindow` rather than a third copy of the same sixty lines — this section had *none* of
 * it, so each of its six charts zoomed a private copy while still sharing the crosshair.
 */
const section = useSectionWindow(
  // The longest series, not the first: that is what `mergeOverlay` uses as its spine, so a window
  // clamped against the first host's count could slide past the rows actually drawn. It also needs
  // no fallback for "no data" — a reduce over nothing is zero.
  () => fetched.value.reduce((longest, one) => Math.max(longest, one.buckets.length), 0),
  () => {
    crosshair.value = null
    pinned.value = null
  },
)

/**
 * One request per queue, awaited together.
 *
 * `Promise.all` rather than a sequential loop: the requests are independent, and a loop's first
 * failure abandoned the queues after it — so on a three-queue host one slow backend hid two
 * healthy charts.
 */
const { data, error, loading, refresh } = usePoll(
  async () => {
    const asked = period.resolve()
    return Promise.all(
      props.queues.map(async (q) => ({
        name: q.name,
        buckets: await client.metricSeries({
          queue: q.name,
          from: asked.from,
          to: asked.to,
          bucket_secs: asked.bucketSecs,
        }),
      })),
    )
  },
  { paused: collapsed, intervalMs: POLL_MS },
)

// A period change is a new question; ask it now rather than at the next tick.
watch(period.spec, () => {
  section.reset()
  void refresh()
})

const fetched = computed<{ name: string; buckets: MetricSeriesBucket[] }[]>(() => data.value ?? [])

/** The same window applied to every queue, so a crosshair means one instant across all of them. */
const rows = computed(() =>
  fetched.value.map((row) => ({ name: row.name, buckets: section.slice(row.buckets) })),
)
</script>

<template>
  <section class="queue-perqueue">
    <header class="queue-perqueue-head" @click="collapsed = !collapsed">
      <!-- One glyph; `panel.css` turns it a quarter turn while the body is absent. -->
      <button class="queue-perqueue-toggle" type="button" :aria-expanded="!collapsed">
        <ChartIcon name="chevron-down" :size="14" />
      </button>
      <h3>Per-queue metrics</h3>
      <span class="queue-metrics-sub">
        latency + throughput per queue · pick a period · click to expand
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

    <div v-if="error" class="queue-panel-err">Per-queue metrics: {{ error }}</div>

    <div v-if="!collapsed" class="queue-perqueue-body">
      <PerQueueCard
        v-for="row in rows"
        :key="row.name"
        :name="row.name"
        :buckets="row.buckets"
        :crosshair="crosshair"
        :pinned="pinned"
        :loading="loading"
        @zoom="section.zoom"
      />
    </div>
  </section>
</template>
