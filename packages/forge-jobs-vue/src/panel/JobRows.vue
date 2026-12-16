<script setup lang="ts">
/**
 * The rows of a job table: a checkbox column, the columns, and the click that
 * opens a job.
 *
 * Shared by the Jobs tab, the Retries/Dead panels and the Scheduled tab, which all
 * render the same shape over different queries.
 */
import type { JobRowDto } from '../api/generated'
import { attemptsLabel, useAccess } from './access'
import { heartbeatCell } from './jobs'

const props = defineProps<{
  rows: readonly JobRowDto[]
  /** Ids currently ticked. */
  selected: Set<string>
  /** Recomputed by the caller each poll, so heartbeat ages advance. */
  now: number
  /** What the empty table says. The wording differs per tab. */
  emptyText: string
}>()

const emit = defineEmits<{
  inspect: [id: string]
  toggle: [id: string]
  toggleAll: [on: boolean]
}>()

/** A read-only server mounts no bulk action, so there is nothing to select for. */
const { readOnly, policy } = useAccess()

/** True when every row on this page is ticked — and there is at least one. */
function allTicked(): boolean {
  return props.rows.length > 0 && props.rows.every((r) => props.selected.has(r.id))
}

function localTime(at: string): string {
  return new Date(at).toLocaleTimeString(undefined, {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  })
}
</script>

<template>
  <table class="queue-jobs-table">
    <thead>
      <tr>
        <th v-if="!readOnly" class="queue-jobs-checkcol">
          <input
            type="checkbox"
            title="Toggle all on this page"
            :checked="allTicked()"
            @change="emit('toggleAll', ($event.target as HTMLInputElement).checked)"
          />
        </th>
        <th>Queue</th>
        <th>Kind</th>
        <th>Status</th>
        <th>Attempts</th>
        <th>Heartbeat</th>
        <th>Enqueued</th>
      </tr>
    </thead>
    <tbody>
      <tr
        v-for="row in rows"
        :key="row.id"
        class="queue-jobs-row"
        :class="{ selected: selected.has(row.id) }"
        @click="emit('inspect', row.id)"
      >
        <!-- The checkbox cell swallows the click: ticking a row is not opening it. -->
        <td v-if="!readOnly" class="queue-jobs-checkcol" @click.stop>
          <input
            type="checkbox"
            :checked="selected.has(row.id)"
            @change="emit('toggle', row.id)"
          />
        </td>
        <td>{{ row.queue_name }}</td>
        <td>
          <code>{{ row.kind }}</code>
        </td>
        <td>
          <span :class="`queue-badge is-${row.status}`">{{ row.status }}</span>
        </td>
        <td>{{ attemptsLabel(row, policy(row.queue_name)) }}</td>
        <td>
          <span :class="heartbeatCell(row, now).className">{{
            heartbeatCell(row, now).label
          }}</span>
        </td>
        <td>{{ localTime(row.enqueued_at) }}</td>
      </tr>
      <tr v-if="rows.length === 0">
        <td class="queue-empty" :colspan="readOnly ? 6 : 7">{{ emptyText }}</td>
      </tr>
    </tbody>
  </table>
</template>
