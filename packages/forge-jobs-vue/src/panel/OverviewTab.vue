<script setup lang="ts">
/**
 * The Overview tab: the timeline, the metric panels, the cross-queue totals, and
 * what is running right now.
 *
 * Ported from `forge-jobs-ui::queue_root`'s `overview_tab`. It answers one
 * question — what is the queue doing at this moment — and everything narrower
 * lives behind its own tab.
 */
import { computed, onBeforeUnmount, ref } from 'vue'

import type { QueueOverviewDto } from '../api/generated'
import DbHealthPanel from './DbHealthPanel.vue'
import { agoLabel } from './format'
import PerQueueMetrics from './PerQueueMetrics.vue'
import { COUNT_CHIPS, sumCounts } from './queues'
import ResourcesPanel from './ResourcesPanel.vue'
import TimelinePanel from './TimelinePanel.vue'

const props = defineProps<{ queues: readonly QueueOverviewDto[] }>()

const totals = computed(() => sumCounts(props.queues))

/** Every worker process across every queue, with the queue it belongs to. */
const processes = computed(() =>
  props.queues.flatMap((q) => q.processes.map((p) => ({ queue: q.name, process: p }))),
)

/**
 * Ticked once a second so the heartbeat column ages.
 *
 * The rows themselves come from the panel's poll; this only moves the "12s ago",
 * which does not justify a re-fetch.
 */
const now = ref(Date.now())
const tick = setInterval(() => (now.value = Date.now()), 1000)
onBeforeUnmount(() => clearInterval(tick))
</script>

<template>
  <div class="queue-overview">
    <TimelinePanel />
    <ResourcesPanel />
    <DbHealthPanel />
    <PerQueueMetrics :queues="queues" />

    <div class="queue-overview-summary">
      <ul class="queue-summary">
        <li
          v-for="chip in COUNT_CHIPS"
          :key="chip.key"
          class="queue-chip"
          :class="`is-${chip.status}`"
        >
          <span class="queue-chip-n">{{ totals[chip.key] }}</span>
          <span class="queue-chip-label">{{ chip.summary }}</span>
        </li>
      </ul>
    </div>

    <section class="queue-overview-procs">
      <h3>Live processes</h3>
      <div v-if="processes.length === 0" class="queue-empty">
        No worker processes are running.
      </div>
      <table v-else class="queue-procs-table">
        <thead>
          <tr>
            <th>Queue</th>
            <th>Process</th>
            <th>Current job</th>
            <th>Heartbeat</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in processes" :key="row.process.process_id">
            <td>{{ row.queue }}</td>
            <td>
              <code>{{ row.process.process_id }}</code>
            </td>
            <td>{{ row.process.current_job_id ?? 'idle' }}</td>
            <td>{{ agoLabel(row.process.heartbeat_at, now) }}</td>
          </tr>
        </tbody>
      </table>
    </section>
  </div>
</template>
