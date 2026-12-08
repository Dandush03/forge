<script setup lang="ts">
/**
 * The Scheduled tab: pending jobs queued for a future run time.
 *
 * Ported from `forge-jobs-ui::scheduled`. Not the Cron tab — a cron row is a
 * recurring *schedule* that synthesizes jobs, while these are one-off rows already
 * in the queue and not yet eligible to claim. The Rails analogue is
 * `MyJob.set(wait_until:).perform_later`.
 */
import { computed, ref } from 'vue'

import { useAccess } from './access'
import { useQueueClient } from './context'
import { absoluteMinute, firesIn } from './format'
import { usePoll } from './usePoll'

/** Scheduled rows move slowly compared to running work. */
const POLL_MS = 5000

const emit = defineEmits<{ change: [] }>()

const client = useQueueClient()
const { readOnly } = useAccess()
const actionError = ref<string | null>(null)
/** Advanced each poll so "fires in" counts down while the tab is open. */
const now = ref(Date.now())

const { data, error, refresh } = usePoll(
  () => {
    now.value = Date.now()
    return client.scheduled()
  },
  { intervalMs: POLL_MS },
)

const rows = computed(() => data.value ?? [])

/**
 * Advance a job's `scheduled_at` to now.
 *
 * `false` means it was no longer pending — somebody else already ran it, or it was
 * deleted. Not an error, but not silence either: the table refreshes so the
 * operator sees what actually happened to the row they clicked.
 */
async function runNow(id: string): Promise<void> {
  try {
    const advanced = await client.runNow(id)
    actionError.value = advanced ? null : 'That job is no longer pending — nothing to advance.'
    emit('change')
    await refresh()
  } catch (cause) {
    actionError.value = `Run now failed: ${cause instanceof Error ? cause.message : String(cause)}`
  }
}
</script>

<template>
  <div class="queue-scheduled">
    <header class="queue-scheduled-head">
      <h3>Scheduled jobs</h3>
      <p class="queue-scheduled-sub">
        Pending rows queued for a future run time (the Rails <code>wait_until:</code> cohort).
        Distinct from Cron schedules — these are one-off, not recurring. Hit "Run now" to
        advance <code>scheduled_at</code> to now so the next worker claim picks it up.
      </p>
    </header>

    <div v-if="error" class="queue-panel-err">Scheduled load: {{ error }}</div>
    <div v-if="actionError" class="queue-panel-note">{{ actionError }}</div>

    <div v-if="rows.length === 0 && !error" class="queue-empty">
      Nothing scheduled. Enqueue with a future <code>run_at</code> to land here.
    </div>

    <table v-else class="queue-scheduled-table">
      <thead>
        <tr>
          <th>Kind</th>
          <th>Queue</th>
          <th>Scheduled for</th>
          <th>Fires in</th>
          <th v-if="!readOnly">Actions</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="row in rows" :key="row.id" class="queue-scheduled-row">
          <td class="queue-scheduled-kind">{{ row.kind }}</td>
          <td class="queue-scheduled-queue">{{ row.queue_name }}</td>
          <td class="queue-scheduled-at" :title="row.scheduled_at">
            {{ absoluteMinute(row.scheduled_at) }}
          </td>
          <td class="queue-scheduled-relative">{{ firesIn(row.scheduled_at, now) }}</td>
          <td v-if="!readOnly" class="queue-scheduled-actions">
            <button
              class="queue-scheduled-run-now"
              type="button"
              title="Advance scheduled_at to now so the next worker claim picks this up immediately"
              @click="runNow(row.id)"
            >
              Run now
            </button>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
