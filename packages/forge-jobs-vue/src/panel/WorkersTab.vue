<script setup lang="ts">
/**
 * The Workers tab: one card per live worker process.
 *
 * Ported from `forge-jobs-ui::workers`. Where the Overview and Queues tabs are
 * queue-centric — one card per queue, listing who runs it — this is
 * worker-centric: what each process declared, what the rebalancer gave it, and
 * whether it is still talking.
 *
 * The unassigned-queue banner is the point of the tab. A configured queue no live
 * worker covers accepts jobs and never runs them, and nothing else in the panel
 * says so.
 */
import { computed } from 'vue'

import type { WorkerDto } from '../api/generated'
import { useQueueClient } from './context'
import { usePoll } from './usePoll'

/** Kept local rather than shared with the Overview rows, so the two can diverge. */
const HEARTBEAT_OK_SECS = 30
const HEARTBEAT_WARN_SECS = 90

const client = useQueueClient()
const { data, error } = usePoll(() => client.workers())

const workers = computed(() => data.value?.workers ?? [])
const unassigned = computed(() => data.value?.unassigned_queues ?? [])

/** The health dot, from the age the server already computed. */
function dotClass(worker: WorkerDto): string {
  if (worker.heartbeat_age_seconds <= HEARTBEAT_OK_SECS) {
    return 'worker-dot is-ok'
  }
  return worker.heartbeat_age_seconds <= HEARTBEAT_WARN_SECS
    ? 'worker-dot is-warn'
    : 'worker-dot is-down'
}

/** A queue chip, with its slot count when the rebalancer gave it any. */
function queueLabel(worker: WorkerDto, queue: string): string {
  const slots = worker.slots.find((s) => s.queue_name === queue)?.slots ?? 0
  return slots > 0 ? `${queue} ×${slots}` : queue
}
</script>

<template>
  <div class="worker-view">
    <div v-if="error" class="queue-panel-err">Could not load workers: {{ error }}</div>

    <div v-if="unassigned.length > 0" class="worker-unassigned" role="alert">
      <strong>⚠ Unassigned queues: </strong>{{ unassigned.join(', ') }}
      <span class="worker-unassigned-hint">
        — no live worker is consuming these; their jobs won't run until one declares them.
      </span>
    </div>

    <div v-if="workers.length === 0" class="queue-empty">No worker processes are running.</div>

    <div v-else class="worker-cards">
      <article v-for="worker in workers" :key="worker.host_id" class="worker-card">
        <header class="worker-card-head">
          <span
            :class="dotClass(worker)"
            :title="`heartbeat ${worker.heartbeat_age_seconds}s ago`"
          />
          <h3 class="worker-card-name">{{ worker.worker_name ?? worker.host_id }}</h3>
          <code v-if="worker.worker_name" class="worker-card-host">{{ worker.host_id }}</code>
          <span class="worker-card-meta">
            workers {{ worker.workers_live }} · in-flight {{ worker.in_flight }} · hb
            {{ worker.heartbeat_age_seconds }}s
          </span>
        </header>

        <div class="worker-card-queues">
          <span v-if="worker.queues.length === 0" class="worker-queue-none">
            no queues declared
          </span>
          <span v-for="queue in worker.queues" v-else :key="queue" class="worker-queue-chip">
            {{ queueLabel(worker, queue) }}
          </span>
        </div>
      </article>
    </div>
  </div>
</template>
