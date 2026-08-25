<script setup lang="ts">
/**
 * One queue's control surface: its counts, its workers, and every knob that
 * changes how it runs.
 *
 * Ported from `forge-jobs-ui::overview::QueueCard`. Every write goes straight to
 * the host and the card redraws from the next poll, so what is on screen is the
 * server's answer rather than an optimistic guess that might not have landed.
 */
import { computed, onBeforeUnmount, ref } from 'vue'

import type { QueueOverviewDto } from '../api/generated'
import { useQueueClient } from './context'
import {
  COUNT_CHIPS,
  LIMITS,
  clampedInput,
  heartbeatClass,
  pulseClass,
  throttleRemaining,
  uptimeLabel,
} from './queues'
import { secondsSince } from './format'

const props = defineProps<{ queue: QueueOverviewDto }>()
const emit = defineEmits<{ change: [] }>()

const client = useQueueClient()
const actionError = ref<string | null>(null)

/**
 * A one-second tick, for the throttle countdown.
 *
 * Its own timer rather than the panel's poll: the badge counts down every second,
 * and re-fetching the whole overview that often to move a number is not a trade
 * worth making.
 */
const now = ref(Date.now())
const tick = setInterval(() => (now.value = Date.now()), 1000)
onBeforeUnmount(() => clearInterval(tick))

const liveWorkers = computed(() => props.queue.processes.length)
const inFlight = computed(
  () => props.queue.processes.filter((p) => p.current_job_id !== null).length,
)
const throttled = computed(() => throttleRemaining(props.queue.throttled_until, now.value))

function failed(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** Send one change, then let the panel re-fetch. */
async function send(what: string, call: Promise<unknown>): Promise<void> {
  try {
    await call
    actionError.value = null
    emit('change')
  } catch (cause) {
    actionError.value = `${what} failed: ${failed(cause)}`
  }
}

function togglePause(): void {
  void send('Pause', client.setPaused(props.queue.name, { paused: !props.queue.paused }))
}

function setWorkers(event: Event): void {
  const n = clampedInput((event.target as HTMLInputElement).value, LIMITS.workers.min, LIMITS.workers.max)
  if (n !== null) {
    void send('Worker count', client.setMaxWorkers(props.queue.name, { n }))
  }
}

function setRetention(field: 'done' | 'dead', event: Event): void {
  const limits = field === 'done' ? LIMITS.retainDone : LIMITS.retainDead
  const n = clampedInput((event.target as HTMLInputElement).value, limits.min, limits.max)
  if (n === null) {
    return
  }
  void send(
    'Retention',
    client.setRetention(props.queue.name, {
      done_days: field === 'done' ? n : props.queue.retain_done_days,
      dead_days: field === 'dead' ? n : props.queue.retain_dead_days,
    }),
  )
}

function setBackoff(field: 'enabled' | 'base' | 'max', event: Event): void {
  const target = event.target as HTMLInputElement
  const n =
    field === 'enabled'
      ? null
      : clampedInput(target.value, LIMITS.backoffSecs.min, LIMITS.backoffSecs.max)
  if (field !== 'enabled' && n === null) {
    return
  }
  void send(
    'Backoff',
    client.setBackoff(props.queue.name, {
      enabled: field === 'enabled' ? target.checked : props.queue.backoff_enabled,
      base_seconds: field === 'base' ? n! : props.queue.backoff_base_seconds,
      max_seconds: field === 'max' ? n! : props.queue.backoff_max_seconds,
    }),
  )
}

/** Apply every queue's retention policy right now, rather than at the next tick. */
function cleanupNow(): void {
  void send('Cleanup', client.cleanup())
}
</script>

<template>
  <article class="queue-card">
    <header class="queue-card-head">
      <span :class="pulseClass(queue.paused, liveWorkers)" />
      <h3 class="queue-card-name">{{ queue.name }}</h3>
      <span class="queue-card-meta">
        workers {{ liveWorkers }}/{{ queue.max_workers }} · in-flight {{ inFlight }}
      </span>
      <span
        v-if="throttled !== null"
        class="queue-card-throttle"
        title="Queue is in a backoff cool-down — not claiming new jobs until this elapses"
      >
        throttled · resuming in {{ throttled }}s
      </span>
      <div class="queue-card-controls">
        <label class="queue-card-workers">
          Workers
          <input
            type="number"
            :min="LIMITS.workers.min"
            :max="LIMITS.workers.max"
            :value="queue.max_workers"
            @change="setWorkers"
          />
        </label>
        <button
          class="queue-card-pause"
          type="button"
          :class="{ 'is-paused': queue.paused }"
          :title="
            queue.paused ? 'Resume picking new jobs' : 'Pause: workers finish current job then idle'
          "
          @click="togglePause"
        >
          {{ queue.paused ? 'Resume' : 'Pause' }}
        </button>
      </div>
    </header>

    <div v-if="actionError" class="queue-panel-err">{{ actionError }}</div>

    <ul class="queue-card-counts">
      <li
        v-for="chip in COUNT_CHIPS"
        :key="chip.key"
        class="queue-chip"
        :class="[`is-${chip.status}`, { 'is-zero': queue.counts[chip.key] === 0 }]"
      >
        <span class="queue-chip-n">{{ queue.counts[chip.key] }}</span>
        <span class="queue-chip-label">{{ chip.label }}</span>
      </li>
    </ul>

    <details class="queue-card-procs">
      <summary>Processes ({{ liveWorkers }})</summary>
      <ul class="queue-card-proc-list">
        <li v-for="p in queue.processes" :key="p.process_id" class="queue-proc">
          <span
            :class="heartbeatClass(p, now)"
            :title="`${secondsSince(p.heartbeat_at, now)}s ago`"
          />
          <span class="queue-proc-id">{{ p.process_id }}</span>
          <span class="queue-proc-job">{{ p.current_job_id ?? 'idle' }}</span>
          <span class="queue-proc-uptime">up {{ uptimeLabel(p.started_at, now) }}</span>
        </li>
      </ul>
    </details>

    <footer class="queue-card-foot">
      <label class="queue-card-retain">
        retain done (d)
        <input
          type="number"
          :min="LIMITS.retainDone.min"
          :max="LIMITS.retainDone.max"
          :value="queue.retain_done_days"
          @change="setRetention('done', $event)"
        />
      </label>
      <label class="queue-card-retain">
        retain dead (d)
        <input
          type="number"
          :min="LIMITS.retainDead.min"
          :max="LIMITS.retainDead.max"
          :value="queue.retain_dead_days"
          @change="setRetention('dead', $event)"
        />
      </label>
      <label
        class="queue-card-backoff-toggle"
        title="When on, throttle re-queues use the per-queue exponential curve. Off keeps the legacy flat 60s delay."
      >
        <input
          type="checkbox"
          :checked="queue.backoff_enabled"
          @change="setBackoff('enabled', $event)"
        />
        backoff
      </label>
      <label
        class="queue-card-retain"
        title="Initial throttle delay; doubles on each consecutive throttle."
      >
        base (s)
        <input
          type="number"
          :min="LIMITS.backoffSecs.min"
          :max="LIMITS.backoffSecs.max"
          :value="queue.backoff_base_seconds"
          :disabled="!queue.backoff_enabled"
          @change="setBackoff('base', $event)"
        />
      </label>
      <label class="queue-card-retain" title="Ceiling on the exponential curve.">
        max (s)
        <input
          type="number"
          :min="LIMITS.backoffSecs.min"
          :max="LIMITS.backoffSecs.max"
          :value="queue.backoff_max_seconds"
          :disabled="!queue.backoff_enabled"
          @change="setBackoff('max', $event)"
        />
      </label>
      <button
        class="queue-card-cleanup"
        type="button"
        title="Apply retention now across all queues (next auto-tick runs every 5 min)"
        @click="cleanupNow"
      >
        Cleanup now
      </button>
    </footer>
  </article>
</template>
