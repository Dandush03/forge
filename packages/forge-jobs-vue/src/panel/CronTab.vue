<script setup lang="ts">
/**
 * The Cron tab: recurring schedules, and the control surface for them.
 *
 * Ported from `forge-jobs-ui::cron`. The cron service evaluates these rows on its
 * own tick and enqueues jobs from them; nothing here fires anything itself except
 * the explicit "Run now".
 */
import { computed, ref } from 'vue'

import { useQueueClient } from './context'
import CronRow from './CronRow.vue'
import { usePoll } from './usePoll'

const POLL_MS = 5000

const emit = defineEmits<{ change: [] }>()

const client = useQueueClient()
/** Advanced each poll so "next: in 4m" counts down. */
const now = ref(Date.now())

const { data, error, refresh } = usePoll(
  () => {
    now.value = Date.now()
    return client.cron()
  },
  { intervalMs: POLL_MS },
)

const rows = computed(() => data.value ?? [])

/** A row changed something: refetch here, and tell the panel so the rest follows. */
function changed(): void {
  void refresh()
  emit('change')
}
</script>

<template>
  <div class="queue-cron">
    <header class="queue-cron-head">
      <h3>Recurring schedules</h3>
      <p class="queue-cron-sub">
        Each schedule fires a queue job on its cron cadence. Pause to stop firing; edit the
        expression to change cadence; Run now to enqueue a one-off without waiting for the next
        tick.
      </p>
    </header>

    <div v-if="error" class="queue-panel-err">Cron load: {{ error }}</div>

    <div v-if="rows.length === 0 && !error" class="queue-empty">
      No cron schedules registered yet.
    </div>

    <ul v-else class="queue-cron-list">
      <CronRow v-for="row in rows" :key="row.name" :row="row" :now="now" @change="changed" />
    </ul>
  </div>
</template>
