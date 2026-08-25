<script setup lang="ts">
/**
 * The per-job drawer: fetch one job, show it, and act on it.
 *
 * Ported from `forge-jobs-ui::inspector`. Opened by an id rather than a row, so a
 * host can deep-link straight to a job it has the id of, whichever tab is showing.
 */
import { ChartIcon } from '@dandush03/charts-vue'
import { computed, ref, shallowRef, watch } from 'vue'

import type { JobInspectDto } from '../api/generated'
import { useQueueClient } from './context'
import { useOverlay } from './focus'
import JobDetail from './JobDetail.vue'

const props = defineProps<{
  /** The job to show, or `null` for a closed drawer. */
  selected: string | null
}>()

const emit = defineEmits<{ close: []; change: [] }>()

const client = useQueueClient()
/**
 * `shallowRef`, not `ref`.
 *
 * A job's payload is `JsonValue`, which is recursive, and `ref`'s deep unwrapping
 * walks the type until the checker gives up. It is also the right choice on its own
 * terms: the whole object is replaced on every fetch, never edited in place.
 */
const detail = shallowRef<JobInspectDto | null>(null)
const error = ref<string | null>(null)
const loading = ref(false)
const drawer = ref<HTMLElement | null>(null)

function close(): void {
  emit('close')
}

// No `initial`: focus starts on the drawer itself, so the job being inspected is
// announced before its controls are.
useOverlay({ open: computed(() => props.selected !== null), root: drawer, close })

watch(
  () => props.selected,
  async (id) => {
    detail.value = null
    error.value = null
    if (id === null) {
      return
    }
    loading.value = true
    try {
      detail.value = await client.inspect(id)
    } catch (cause) {
      error.value = cause instanceof Error ? cause.message : String(cause)
    } finally {
      loading.value = false
    }
  },
  { immediate: true },
)

/**
 * Retry, requeue or delete this job, then close.
 *
 * The drawer closes only on success. Leaving it open on a failure keeps the job —
 * and the error explaining why nothing happened — in front of the operator.
 */
async function act(id: string, what: 'retry' | 'requeue' | 'delete'): Promise<void> {
  const call = {
    retry: () => client.retry({ ids: [id] }),
    requeue: () => client.requeue({ ids: [id] }),
    delete: () => client.remove({ ids: [id] }),
  }[what]
  try {
    await call()
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
    return
  }
  emit('change')
  emit('close')
}
</script>

<template>
  <template v-if="selected !== null">
    <button class="queue-drawer-scrim" type="button" aria-label="Close job inspector" @click="close" />
    <aside ref="drawer" class="queue-drawer" role="dialog" aria-modal="true" aria-labelledby="forge-job-title" tabindex="-1">
      <header class="queue-drawer-head">
        <h3 id="forge-job-title">Job</h3>
        <button class="queue-drawer-close" type="button" title="Close" aria-label="Close job inspector" @click="close">
          <ChartIcon name="close" :size="18" />
        </button>
      </header>

      <div v-if="error" class="queue-panel-err">{{ error }}</div>

      <div v-if="loading && detail === null" class="queue-drawer-loading">Loading…</div>
      <JobDetail
        v-else-if="detail"
        :detail="detail"
        @act="act(detail.row.id, $event)"
      />
      <div v-else class="queue-drawer-empty">No detail.</div>
    </aside>
  </template>
</template>
