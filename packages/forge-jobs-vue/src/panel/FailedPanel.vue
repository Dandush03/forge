<script setup lang="ts">
/**
 * The Retries and Dead tabs: jobs that failed, and what to do about them.
 *
 * Ported from `forge-jobs-ui::failed`. One component for both surfaces because
 * they are the same table over a different status — see {@link failedCopy} for
 * everything that genuinely differs.
 */
import { ChartIcon } from '@dandush03/charts-vue'
import { computed, ref, watch } from 'vue'

import { attemptsLabel, useAccess } from './access'
import { useConfirmer, useQueueClient } from './context'
import type { FailedMode } from './jobs'
import {
  affectedQueues,
  failedBulkPrompt,
  failedCopy,
  retryAllNote,
  toFilterDto,
  truncate,
} from './jobs'
import { usePoll } from './usePoll'

/** How many rows either surface shows. Both are triage views, not archives. */
const ROW_LIMIT = 100
const POLL_MS = 5000

const props = defineProps<{ mode: FailedMode }>()
const emit = defineEmits<{ inspect: [id: string]; change: [] }>()

const client = useQueueClient()
const confirmer = useConfirmer()
const { readOnly, queues, policy } = useAccess()
const copy = computed(() => failedCopy(props.mode))
const note = ref<string | null>(null)
const actionError = ref<string | null>(null)
/** The queue the list and its bulk actions are scoped to; `''` is every queue. */
const scope = ref('')
const queueNames = computed(() => queues.value.map((q) => q.name))

const { data, error, refresh } = usePoll(
  () =>
    client.jobs({
      filter: toFilterDto({ queue: scope.value, kind: '', status: copy.value.status, search: '' }),
      limit: ROW_LIMIT,
      offset: 0,
    }),
  { intervalMs: POLL_MS },
)
watch(scope, () => void refresh())

const rows = computed(() => data.value?.rows ?? [])
const queueName = computed(() => (scope.value === '' ? null : scope.value))

/** When a row last did anything: finished, started, or was enqueued. */
function when(row: { completed_at: string | null; started_at: string | null; enqueued_at: string }): string {
  return new Date(row.completed_at ?? row.started_at ?? row.enqueued_at).toLocaleTimeString(
    undefined,
    { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false },
  )
}

function failed(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

function prompt(action: 'retry' | 'purge'): string {
  const status = copy.value.status
  return failedBulkPrompt(action, status, scope.value, affectedQueues(queues.value, status))
}

async function retryAll(): Promise<void> {
  const shown = rows.value.length
  try {
    const requeued = await client.retryAllByStatus({
      status: copy.value.status,
      queue_name: queueName.value,
    })
    note.value = retryAllNote(requeued, shown)
    actionError.value = null
    emit('change')
    await refresh()
  } catch (cause) {
    actionError.value = `Retry all failed: ${failed(cause)}`
  }
}

/**
 * Retry the scoped queue at once; across every queue, only after a confirmation
 * that names them.
 */
function askRetryAll(): void {
  if (scope.value !== '') {
    void retryAll()
    return
  }
  confirmer.ask(prompt('retry'), copy.value.retryAll, () => void retryAll())
}

async function retryOne(id: string): Promise<void> {
  try {
    await client.retry({ ids: [id] })
    actionError.value = null
    emit('change')
    await refresh()
  } catch (cause) {
    actionError.value = `Retry failed: ${failed(cause)}`
  }
}

/** Delete every job in this status, on the scoped queue or on every queue named. */
function askPurge(): void {
  const status = copy.value.status
  const queue_name = queueName.value
  confirmer.ask(prompt('purge'), `Purge ${status}`, () => {
    client.removeByStatus({ status, queue_name }).then(
      () => {
        actionError.value = null
        emit('change')
        void refresh()
      },
      (cause: unknown) => (actionError.value = `Purge failed: ${failed(cause)}`),
    )
  })
}
</script>

<template>
  <section :class="copy.sectionClass">
    <header class="queue-failed-head">
      <span class="queue-failed-title">{{ copy.icon }} {{ copy.title }} ({{ rows.length }})</span>
      <select v-model="scope" class="queue-failed-scope" aria-label="Queue">
        <option value="">All queues</option>
        <option v-for="name in queueNames" :key="name" :value="name">{{ name }}</option>
      </select>
      <template v-if="rows.length > 0 && !readOnly">
        <button class="queue-failed-retry-all" type="button" @click="askRetryAll">
          {{ copy.retryAll }}
        </button>
        <button
          class="queue-jobs-purge"
          type="button"
          title="Delete every job in this status"
          @click="askPurge"
        >
          Purge {{ copy.title.toLowerCase() }}
        </button>
      </template>
    </header>

    <div v-if="error" class="queue-panel-err">Load failed: {{ error }}</div>
    <div v-if="actionError" class="queue-panel-err">{{ actionError }}</div>
    <div v-if="note" class="queue-panel-note">{{ note }}</div>

    <div v-if="rows.length === 0 && !error" class="queue-empty">{{ copy.empty }}</div>

    <table v-else class="queue-failed-table">
      <thead>
        <tr>
          <th>Queue</th>
          <th>Kind</th>
          <th>Attempts</th>
          <th>Last error</th>
          <th>When</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="row in rows"
          :key="row.id"
          class="queue-failed-row"
          @click="emit('inspect', row.id)"
        >
          <td>{{ row.queue_name }}</td>
          <td>
            <code>{{ row.kind }}</code>
          </td>
          <td>
            <span :class="`queue-badge is-${row.status}`">{{ row.status }}</span>
            <span class="queue-failed-attempts">{{
              attemptsLabel(row, policy(row.queue_name))
            }}</span>
          </td>
          <td class="queue-failed-err" :title="row.last_error ?? '—'">
            {{ truncate(row.last_error ?? '—', 80) }}
          </td>
          <td>{{ when(row) }}</td>
          <td>
            <button
              v-if="!readOnly"
              class="queue-failed-retry"
              type="button"
              @click.stop="retryOne(row.id)"
            >
              <ChartIcon name="reset" :size="13" />
              Retry
            </button>
          </td>
        </tr>
      </tbody>
    </table>
  </section>
</template>
