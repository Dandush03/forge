<script setup lang="ts">
/**
 * One recurring schedule: its cadence, its state, and the four things an operator
 * can do to it.
 *
 * Ported from `forge-jobs-ui::cron`'s `CronRow`. Each button tracks its own
 * in-flight state so pausing a schedule does not grey out "Run now" beside it.
 */
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import type { CronScheduleDto } from '../api/generated'
import { useAccess } from './access'
import { useQueueClient } from './context'
import { absoluteBoth, relativeLabel, toggleLabel } from './cron'
import { truncate } from './jobs'

/** How long "Queued ✓" stays up after a manual fire. */
const FLASH_MS = 1500

const props = defineProps<{
  row: CronScheduleDto
  /** Recomputed by the parent each poll, so the relative labels advance. */
  now: number
}>()

const emit = defineEmits<{ change: [] }>()

const client = useQueueClient()
const { readOnly } = useAccess()
const expr = ref(props.row.cron_expr)
const saveError = ref<string | null>(null)
const busy = ref({ toggle: false, save: false, dedupe: false, run: false })
const flash = ref(false)
let flashTimer: ReturnType<typeof setTimeout> | null = null

/**
 * Follow the server's expression while the operator is not editing.
 *
 * The comparison is against the *current* input rather than the value this row was
 * created with — a stale snapshot is how the Rust's earlier version left the Pause
 * label showing the opposite of the truth after a write.
 */
watch(
  () => props.row.cron_expr,
  (next, prev) => {
    if (expr.value === prev) {
      expr.value = next
    }
  },
)

const dedupeOn = computed(() => props.row.dedupe_key !== null)
const nextFire = computed(() => relativeLabel(props.row.next_fire_at, 'ago', 'in', props.now))
const lastFire = computed(() => relativeLabel(props.row.last_fired_at, 'ago', 'in', props.now))
const fireTitle = computed(
  () =>
    `next fire: ${absoluteBoth(props.row.next_fire_at)}\nlast fire: ${absoluteBoth(props.row.last_fired_at)}`,
)

function failed(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** Pause or resume. The button disables itself while this is in flight. */
async function toggle(): Promise<void> {
  busy.value.toggle = true
  try {
    await client.setCronEnabled(props.row.name, { enabled: !props.row.enabled })
    saveError.value = null
    emit('change')
  } catch (cause) {
    saveError.value = `Pause/resume failed: ${failed(cause)}`
  } finally {
    busy.value.toggle = false
  }
}

/** Skip the round-trip when the expression has not actually changed. */
async function save(): Promise<void> {
  if (expr.value.trim() === props.row.cron_expr.trim()) {
    return
  }
  busy.value.save = true
  saveError.value = null
  try {
    await client.setCronExpr(props.row.name, { expr: expr.value })
    emit('change')
  } catch (cause) {
    saveError.value = `Save failed: ${failed(cause)}`
  } finally {
    busy.value.save = false
  }
}

async function setDedupe(event: Event): Promise<void> {
  const checkbox = event.target as HTMLInputElement
  const previous = dedupeOn.value
  busy.value.dedupe = true
  try {
    await client.setCronDedupe(props.row.name, { dedupe: !previous })
    saveError.value = null
    emit('change')
  } catch (cause) {
    // The browser already flipped it on click, and the bound value did not change
    // — nothing will re-assert it — so put it back by hand.
    checkbox.checked = previous
    saveError.value = `Dedupe change failed: ${failed(cause)}`
  } finally {
    busy.value.dedupe = false
  }
}

/** Fire one job now. The button disables itself while this is in flight. */
async function runNow(): Promise<void> {
  busy.value.run = true
  try {
    await client.triggerCron(props.row.name)
    saveError.value = null
    flash.value = true
    emit('change')
    // A visible beat confirming it fired, before the poll redraws the row.
    flashTimer = setTimeout(() => (flash.value = false), FLASH_MS)
  } catch (cause) {
    saveError.value = `Run now failed: ${failed(cause)}`
  } finally {
    busy.value.run = false
  }
}

onBeforeUnmount(() => {
  if (flashTimer !== null) {
    clearTimeout(flashTimer)
  }
})
</script>

<template>
  <li class="queue-cron-row" :class="{ 'is-paused': !row.enabled }">
    <header class="queue-cron-row-head">
      <span :class="`queue-cron-dot ${row.enabled ? 'is-on' : 'is-off'}`" />
      <span class="queue-cron-name">{{ row.name }}</span>
      <span class="queue-cron-meta">
        kind: {{ row.kind }} · queue: {{ row.queue_name ?? '(router)' }}
      </span>
      <template v-if="!readOnly">
      <button
        class="queue-cron-toggle"
        type="button"
        :class="{ 'is-paused': !row.enabled }"
        :disabled="busy.toggle"
        :title="row.enabled ? 'Pause this schedule' : 'Resume this schedule'"
        @click="toggle"
      >
        {{ toggleLabel(row.enabled, busy.toggle) }}
      </button>
      <button
        class="queue-cron-run"
        type="button"
        :disabled="busy.run"
        title="Fire one job now and advance next_fire_at"
        @click="runNow"
      >
        {{ flash ? 'Queued ✓' : busy.run ? 'Running…' : 'Run now' }}
      </button>
      </template>
    </header>

    <div v-if="readOnly" class="queue-cron-expr">
      <span class="queue-cron-expr-label">cron expr</span>
      <code>{{ row.cron_expr }}</code>
      <span class="queue-cron-dedupe">skip if running: {{ dedupeOn ? 'yes' : 'no' }}</span>
    </div>
    <div v-else class="queue-cron-expr">
      <label class="queue-cron-expr-label">cron expr</label>
      <input v-model="expr" class="queue-cron-expr-input" type="text" spellcheck="false" />
      <button class="queue-cron-save" type="button" :disabled="busy.save" @click="save">
        {{ busy.save ? 'Saving…' : 'Save' }}
      </button>
      <label
        class="queue-cron-dedupe"
        title="Skip a firing if the previous run is still pending or in progress"
      >
        <input
          type="checkbox"
          :checked="dedupeOn"
          :disabled="busy.dedupe"
          @change="setDedupe"
        />
        skip if running
      </label>
    </div>

    <div v-if="saveError" class="queue-cron-save-err">{{ saveError }}</div>

    <footer class="queue-cron-row-foot">
      <span class="queue-cron-fire" :title="fireTitle">
        next: {{ nextFire }} · last: {{ lastFire }}
      </span>
      <span v-if="row.last_error" class="queue-cron-err" :title="row.last_error">
        ⚠ {{ truncate(row.last_error, 80) }}
      </span>
    </footer>
  </li>
</template>
