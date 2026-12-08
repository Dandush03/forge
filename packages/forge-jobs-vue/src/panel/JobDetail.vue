<script setup lang="ts">
/**
 * One job's detail, given a job that exists.
 *
 * Split from {@link JobInspector} so this half never has to ask whether it has a
 * job: the drawer decides that, and everything here reads a non-optional
 * `JobInspectDto`. It is also what keeps either file short enough to read.
 */
import { computed } from 'vue'

import type { JobInspectDto } from '../api/generated'
import { attemptsLabel, payloadHidden, useAccess } from './access'
import { readHistory } from './jobs'

const props = defineProps<{ detail: JobInspectDto }>()

const emit = defineEmits<{ act: [what: 'retry' | 'requeue' | 'delete'] }>()

const { caps, readOnly, policy } = useAccess()
const row = computed(() => props.detail.row)
/** Withheld by the server, or on a queue whose payloads it hides. */
const hidden = computed(
  () => props.detail.payload_redacted === true || payloadHidden(caps.value, props.detail.row.queue_name),
)
const attempts = computed(() => attemptsLabel(row.value, policy(row.value.queue_name)))
const history = computed(() => readHistory(props.detail.error_history))
const payload = computed(() => JSON.stringify(props.detail.payload, null, 2))

/** A timestamp, or an em dash. Local time; an ISO string is not what a human reads. */
function at(value: string | null): string {
  return value === null ? '—' : new Date(value).toLocaleString(undefined, { hour12: false })
}
</script>

<template>
  <div class="queue-drawer-body">
    <dl class="queue-drawer-meta">
      <dt>Id</dt>
      <dd class="queue-drawer-id">{{ row.id }}</dd>
      <dt>Queue</dt>
      <dd>{{ row.queue_name }}</dd>
      <dt>Kind</dt>
      <dd>
        <code>{{ row.kind }}</code>
      </dd>
      <dt>Status</dt>
      <dd>
        <span :class="`queue-badge is-${row.status}`">{{ row.status }}</span>
      </dd>
      <dt>Attempts</dt>
      <dd>{{ attempts }}</dd>
      <dt>Priority</dt>
      <dd>{{ row.priority }}</dd>
      <dt>Enqueued</dt>
      <dd>{{ at(row.enqueued_at) }}</dd>
      <dt>Scheduled</dt>
      <dd>{{ at(row.scheduled_at) }}</dd>
      <dt>Started</dt>
      <dd>{{ at(row.started_at) }}</dd>
      <dt>Completed</dt>
      <dd>{{ at(row.completed_at) }}</dd>
      <dt>Process</dt>
      <dd>{{ row.process_id ?? '—' }}</dd>
      <dt>Dedupe key</dt>
      <dd>{{ row.dedupe_key ?? '—' }}</dd>
      <dt>Last error</dt>
      <dd class="queue-drawer-err">{{ row.last_error ?? '—' }}</dd>
    </dl>

    <section class="queue-drawer-section">
      <h4>Payload</h4>
      <p v-if="hidden" class="queue-drawer-payload-hidden">Payload hidden by the server.</p>
      <pre v-else class="queue-drawer-payload">{{ payload }}</pre>
    </section>

    <section class="queue-drawer-section">
      <h4>Error history ({{ history.length }})</h4>
      <p v-if="history.length === 0" class="queue-drawer-empty">No errors yet.</p>
      <ol v-else class="queue-drawer-history">
        <li v-for="(entry, i) in history" :key="i" class="queue-drawer-history-row">
          <span class="queue-drawer-history-attempt">#{{ i }} · attempt {{ entry.attempt }}</span>
          <span class="queue-drawer-history-at">{{ entry.at }}</span>
          <span class="queue-drawer-history-msg">{{ entry.message }}</span>
        </li>
      </ol>
    </section>
  </div>

  <footer v-if="!readOnly" class="queue-drawer-foot">
    <button class="queue-bulk-btn" type="button" @click="emit('act', 'retry')">Retry</button>
    <button class="queue-bulk-btn" type="button" @click="emit('act', 'requeue')">Requeue</button>
    <button class="queue-bulk-btn is-danger" type="button" @click="emit('act', 'delete')">
      Delete
    </button>
  </footer>
</template>
