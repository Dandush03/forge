<script setup lang="ts">
/**
 * The Jobs tab: every job, filtered, paged, and selectable.
 *
 * Ported from `forge-jobs-ui::job_table`. Two behaviours from the Rust that are
 * load-bearing rather than incidental:
 *
 * - **the kind dropdown re-fetches when the queue changes**, so picking a queue
 *   narrows the kinds to that queue's jobs rather than listing every kind on the
 *   host and offering combinations that match nothing;
 * - **purge follows the active sub-tab and the queue filter**. The Rust's own
 *   comment calls the unscoped version "nuking every queue"; the wording of both
 *   the button and the warning lives in {@link purgePrompt}.
 */
import { computed, ref, watch } from 'vue'

import { doneNeverKept, searchHidden, useAccess } from './access'
import { useConfirmer, useQueueClient } from './context'
import JobRows from './JobRows.vue'
import type { BulkAction } from './jobs'
import {
  JOB_STATUSES,
  PAGE_SIZE,
  noFilters,
  pageLabel,
  prettyStatus,
  purgePrompt,
  toFilterDto,
} from './jobs'
import { usePoll } from './usePoll'
import { runBulk, useSelection } from './useSelection'

const emit = defineEmits<{ inspect: [id: string]; change: [] }>()

const client = useQueueClient()
const confirmer = useConfirmer()
const { caps, readOnly, queues: panelQueues } = useAccess()
const filters = ref(noFilters())
const offset = ref(0)
const selection = useSelection()
const actionError = ref<string | null>(null)
/** Recomputed each poll so the heartbeat column ages while the tab sits open. */
const now = ref(Date.now())

const { data, error, refresh } = usePoll(async () => {
  now.value = Date.now()
  return client.jobs({ filter: toFilterDto(filters.value), limit: PAGE_SIZE, offset: offset.value })
})

const page = computed(() => data.value)
const rows = computed(() => page.value?.rows ?? [])
const total = computed(() => page.value?.total ?? 0)

/** A new filter is a new question, and it starts at the first page. */
watch(
  filters,
  () => {
    offset.value = 0
    void refresh()
  },
  { deep: true },
)
watch(offset, () => void refresh())

/** The queues, for the dropdown. Fetched once — the roster rarely changes. */
const { data: queueList } = usePoll(() => client.queueOverview(), { intervalMs: 0 })
const queueNames = computed(() => (queueList.value ?? []).map((q) => q.name))

/**
 * The status tabs. A delete-on-success queue keeps no `done` row, so a Done tab on
 * it (or on every queue, when they all delete) would always be empty: it is not
 * offered, and a filter left on it falls back to All.
 */
const hideDone = computed(() =>
  doneNeverKept(
    panelQueues.value.length > 0 ? panelQueues.value : (queueList.value ?? []),
    filters.value.queue,
  ),
)
const statusTabs = computed(() => JOB_STATUSES.filter((s) => !(s === 'done' && hideDone.value)))
watch(hideDone, (hide) => {
  if (hide && filters.value.status === 'done') {
    filters.value.status = ''
  }
})

/** The kinds, scoped to the selected queue. */
const kinds = ref<string[]>([])
watch(
  () => filters.value.queue,
  async (queue) => {
    kinds.value = await client.kinds(queue === '' ? undefined : { queue_name: queue })
  },
  { immediate: true },
)

/**
 * No payload search where the server hides payloads: it refuses the search (a
 * search is a content oracle), so the box would only ever answer with an error.
 * A half-typed search is dropped with it, or it would keep filtering unseen.
 */
const noSearch = computed(() => searchHidden(caps.value, filters.value.queue))
watch(
  noSearch,
  (hidden) => {
    if (hidden && filters.value.search !== '') {
      filters.value.search = ''
    }
  },
  { immediate: true },
)

const purge = computed(() => purgePrompt(filters.value.status, filters.value.queue))

const lastRefresh = computed(() =>
  data.value === null
    ? 'refreshing…'
    : `refreshed ${new Date(now.value).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })}`,
)

function clearFilters(): void {
  filters.value = noFilters()
}

function prev(): void {
  offset.value = Math.max(offset.value - PAGE_SIZE, 0)
}

function next(): void {
  if (offset.value + PAGE_SIZE < total.value) {
    offset.value += PAGE_SIZE
  }
}

function toggleAll(on: boolean): void {
  if (on) {
    selection.setAll(rows.value.map((r) => r.id))
  } else {
    selection.clear()
  }
}

function bulk(action: BulkAction): void {
  void runBulk(
    {
      client,
      confirmer,
      selection,
      onDone: () => {
        actionError.value = null
        emit('change')
      },
      onError: (message) => (actionError.value = message),
    },
    action,
  )
}

/** Delete every row the filters match — not just the ones on screen. */
function askPurge(): void {
  const { message, confirmLabel } = purge.value
  const queue = filters.value.queue === '' ? undefined : filters.value.queue
  const status = filters.value.status
  confirmer.ask(message, confirmLabel, () => {
    // `days: 0` is "everything already done", which is the retention-bypass the
    // Rust's own purge performs. It is deliberately not the same call as the
    // per-status delete — `done` has a retention window and the others do not.
    const call =
      status === ''
        ? client.removeDoneOlderThan({ days: 0, queue_name: queue ?? null })
        : client.removeByStatus({ status, queue_name: queue ?? null })
    call.then(
      () => {
        actionError.value = null
        emit('change')
      },
      (cause: unknown) => {
        actionError.value = `purge failed: ${cause instanceof Error ? cause.message : String(cause)}`
      },
    )
  })
}
</script>

<template>
  <section class="queue-jobs">
    <header class="queue-jobs-head">
      <h3>All jobs</h3>
      <span class="queue-jobs-total">{{ total }} matching</span>
      <span
        class="queue-jobs-refresh"
        title="When the table last successfully re-fetched from the host"
        >{{ lastRefresh }}</span
      >
      <button class="queue-jobs-clear" type="button" @click="clearFilters">Clear filters</button>
      <button
        v-if="!readOnly"
        class="queue-jobs-purge"
        type="button"
        title="Delete every row matching the active status sub-tab (or done rows when All is selected)"
        @click="askPurge"
      >
        {{ purge.button }}
      </button>
    </header>

    <nav class="queue-jobs-subtabs">
      <button
        class="queue-subtab"
        type="button"
        :class="{ active: filters.status === '' }"
        @click="filters.status = ''"
      >
        All
      </button>
      <button
        v-for="status in statusTabs"
        :key="status"
        class="queue-subtab"
        type="button"
        :class="{ active: filters.status === status }"
        @click="filters.status = status"
      >
        {{ prettyStatus(status) }}
      </button>
    </nav>

    <div class="queue-jobs-filters">
      <select v-model="filters.queue" class="queue-filter">
        <option value="">All queues</option>
        <option v-for="name in queueNames" :key="name" :value="name">{{ name }}</option>
      </select>
      <select v-model="filters.kind" class="queue-filter">
        <option value="">All kinds</option>
        <option v-for="kind in kinds" :key="kind" :value="kind">{{ kind }}</option>
      </select>
      <input
        v-if="!noSearch"
        v-model="filters.search"
        class="queue-filter-search"
        type="search"
        placeholder="Payload search…"
      />
    </div>

    <div v-if="error" class="queue-panel-err">Jobs load: {{ error }}</div>
    <div v-if="actionError" class="queue-panel-err">{{ actionError }}</div>

    <JobRows
      :rows="rows"
      :selected="selection.ids.value"
      :now="now"
      empty-text="No jobs match these filters."
      @inspect="emit('inspect', $event)"
      @toggle="selection.toggle($event)"
      @toggle-all="toggleAll"
    />

    <footer class="queue-jobs-foot">
      <div class="queue-jobs-paging">
        <button class="queue-page-btn" type="button" :disabled="offset === 0" @click="prev">
          ← Prev
        </button>
        <span class="queue-page-label">{{ pageLabel(total, offset, rows.length) }}</span>
        <button
          class="queue-page-btn"
          type="button"
          :disabled="offset + PAGE_SIZE >= total"
          @click="next"
        >
          Next →
        </button>
      </div>
      <div v-if="!readOnly" class="queue-jobs-bulk" :class="{ active: selection.count() > 0 }">
        <span class="queue-jobs-selected">Selected {{ selection.count() }}</span>
        <button
          class="queue-bulk-btn"
          type="button"
          :disabled="selection.count() === 0"
          @click="bulk('retry')"
        >
          Retry
        </button>
        <button
          class="queue-bulk-btn"
          type="button"
          :disabled="selection.count() === 0"
          @click="bulk('requeue')"
        >
          Requeue
        </button>
        <button
          class="queue-bulk-btn is-danger"
          type="button"
          :disabled="selection.count() === 0"
          @click="bulk('delete')"
        >
          Delete
        </button>
      </div>
    </footer>
  </section>
</template>
