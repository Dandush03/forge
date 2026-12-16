<script setup lang="ts">
/**
 * The Jobs panel: eight tabs over one queue backend.
 *
 * Ported from `forge-jobs-ui::queue_root`. The tabs exist so an operator never
 * sees the whole of the queue's state at once:
 *
 * - **Overview** — the timeline, the metric panels, and what is running now.
 * - **Jobs** — every job, filterable, with bulk actions.
 * - **Scheduled** — one-off rows waiting for a future run time.
 * - **Retries** — jobs mid-retry, which will run again on their own.
 * - **Dead** — jobs that have exhausted their attempts, which will not.
 * - **Cron** — recurring schedules.
 * - **Queues** — per-queue workers, pause, retention and backoff.
 * - **Workers** — one card per process, and which queues nobody is covering.
 *
 * Mount it under {@link provideQueuePanel}, and import `@dandush03/jobs-vue/panel.css`
 * once at the app root.
 */
import { computed, provide, ref, shallowRef } from 'vue'

import type { CapabilitiesDto } from '../api/generated'
import { PANEL_STATE } from './access'
import ConfirmModal from './ConfirmModal.vue'
import { POLL_INTERVAL, REFRESH_TICK, useQueueClient } from './context'
import CronTab from './CronTab.vue'
import FailedPanel from './FailedPanel.vue'
import JobInspector from './JobInspector.vue'
import JobsTab from './JobsTab.vue'
import OverviewTab from './OverviewTab.vue'
import QueueCard from './QueueCard.vue'
import ScheduledTab from './ScheduledTab.vue'
import { TABS, isTabName } from './tabs'
import type { TabName } from './tabs'
import { usePoll } from './usePoll'
import WorkersTab from './WorkersTab.vue'
import { FORGE_MARK_SVG } from './mark'

/** Where the Overview's queue list starts. The header dropdown changes it. */
const DEFAULT_POLL_MS = 2000

/** `0` is manual — mutations still refresh through the tick. */
const INTERVAL_CHOICES = [
  { ms: 0, label: 'Off' },
  { ms: 1000, label: '1s' },
  { ms: 2000, label: '2s' },
  { ms: 5000, label: '5s' },
  { ms: 10000, label: '10s' },
]



const props = defineProps<{
  /**
   * A job to open the drawer on, for a host that deep-links to one. The panel owns
   * its own selection when this is absent.
   */
  selected?: string | null
  /**
   * Which tab is open, for a host that puts it in the URL.
   *
   * **The panel does not touch the address bar.** It has no idea whether it sits under a router, a
   * hash, or a Tauri window with no URL at all — so it reports the tab and takes one back, and the
   * host decides what that means. Bound with `v-model:tab`, a refresh lands where the reader left
   * off; unbound, the panel keeps its own state exactly as before.
   */
  tab?: TabName | null
}>()

const emit = defineEmits<{
  'update:selected': [id: string | null]
  'update:tab': [name: TabName]
}>()

const client = useQueueClient()
/** The panel's own tab, used only when the host does not bind one. */
const ownTab = ref<TabName>('Overview')

const tab = computed({
  // A host-supplied name that is not a tab falls back rather than rendering nothing: the value
  // came from a URL, and a stale bookmark should not show an empty panel.
  get: () => (isTabName(props.tab) ? props.tab : ownTab.value),
  set: (name) => {
    ownTab.value = name
    emit('update:tab', name)
  },
})
const pollMs = ref(DEFAULT_POLL_MS)
const tick = ref(0)
provide(POLL_INTERVAL, pollMs)
provide(REFRESH_TICK, tick)

const ownSelection = ref<string | null>(null)
const selected = computed(() => props.selected ?? ownSelection.value)

/**
 * True while a card field the operator types into is focused.
 *
 * Applying fresh rows rebuilds the cards and resets every input, so a two-second
 * tick would wipe a value the operator is halfway through typing. The counts freeze
 * for the edit and catch up on blur.
 */
const editing = ref(false)

/**
 * Buttons and checkboxes hold no half-typed value, and a click leaves them focused.
 * Freezing on one would leave Pause reading "Pause" after it worked, so the next
 * click would pause the queue again instead of resuming it.
 */
function focused(event: FocusEvent): void {
  editing.value = (event.target as Element).matches('input:not([type=checkbox]), select, textarea')
}

const { data, error, refresh } = usePoll(() => client.queueOverview(), { paused: editing })
const queues = computed(() => data.value ?? [])

/**
 * What this server lets the panel do. Fetched once: a server does not change its
 * mounted routes while it runs. `null` until it answers, and the panel stays
 * read-only until then — see {@link PANEL_STATE}.
 */
const capabilities = shallowRef<CapabilitiesDto | null>(null)
const capabilitiesError = ref<string | null>(null)
client.capabilities().then(
  (caps) => (capabilities.value = caps),
  (cause: unknown) =>
    (capabilitiesError.value = `Could not load the server's capabilities: ${cause instanceof Error ? cause.message : String(cause)}`),
)
provide(PANEL_STATE, { capabilities, queues })
// The panel derives its own view rather than injecting: `inject` reads the parent's provides.
const readOnly = computed(() => capabilities.value?.read_only ?? true)
const payloadsHidden = computed(() => (capabilities.value?.payloads ?? 'hidden') !== 'full')

const demoError = ref<string | null>(null)

/**
 * Something changed the queue.
 *
 * Bumping the tick is what makes every other tab re-fetch at once — without it,
 * retrying a job in the Dead tab leaves the Overview's counts wrong until its own
 * timer comes round.
 */
function changed(): void {
  tick.value += 1
  void refresh()
}

function inspect(id: string): void {
  ownSelection.value = id
  emit('update:selected', id)
}

function closeDrawer(): void {
  ownSelection.value = null
  emit('update:selected', null)
}

/** Enqueue the no-op demo job, for a host proving its wiring. */
async function enqueueDemo(): Promise<void> {
  try {
    await client.enqueueDemo({ payload: {} })
    demoError.value = null
    changed()
  } catch (cause) {
    demoError.value = `Enqueue demo failed: ${cause instanceof Error ? cause.message : String(cause)}`
  }
}
</script>

<template>
  <div class="queue-panel">
    <header class="queue-panel-head">
      <div class="queue-panel-title">
        <span class="queue-brand-mark" v-html="FORGE_MARK_SVG" />
        <h2>Jobs</h2>
      </div>
      <p class="queue-panel-sub">
        Queue worker pool, per-queue control, retry / dead surfaces, cron schedules, and a
        filterable job table. Click any row to inspect.
      </p>
      <div class="queue-panel-actions">
        <label
          class="queue-poll-control"
          title="How often to re-fetch live state from the host"
        >
          Refresh:
          <select v-model.number="pollMs" class="queue-poll-select">
            <option v-for="choice in INTERVAL_CHOICES" :key="choice.ms" :value="choice.ms">
              {{ choice.label }}
            </option>
          </select>
        </label>
        <span v-if="readOnly || payloadsHidden" class="queue-panel-modes">
          <span v-if="readOnly" class="queue-panel-mode">read-only</span>
          <span v-if="payloadsHidden" class="queue-panel-mode">payloads hidden</span>
        </span>
        <button
          v-if="!readOnly"
          class="queue-demo-btn"
          type="button"
          title="Enqueue a no-op demo job onto the `default` queue"
          @click="enqueueDemo"
        >
          Enqueue demo job
        </button>
      </div>
    </header>

    <div v-if="error" class="queue-panel-err">Could not load queue overview: {{ error }}</div>
    <div v-if="demoError" class="queue-panel-err">{{ demoError }}</div>
    <div v-if="capabilitiesError" class="queue-panel-err">{{ capabilitiesError }}</div>

    <nav class="queue-tabs">
      <button
        v-for="name in TABS"
        :key="name"
        class="queue-tab"
        type="button"
        :class="{ active: tab === name }"
        @click="tab = name"
      >
        {{ name }}
      </button>
    </nav>

    <div class="queue-tab-body">
      <OverviewTab v-if="tab === 'Overview'" :queues="queues" />
      <JobsTab v-else-if="tab === 'Jobs'" @inspect="inspect" @change="changed" />
      <ScheduledTab v-else-if="tab === 'Scheduled'" @change="changed" />
      <FailedPanel
        v-else-if="tab === 'Retries'"
        mode="retries"
        @inspect="inspect"
        @change="changed"
      />
      <FailedPanel v-else-if="tab === 'Dead'" mode="dead" @inspect="inspect" @change="changed" />
      <CronTab v-else-if="tab === 'Cron'" @change="changed" />
      <!--
        `focusin` / `focusout` bubble where `focus` / `blur` do not, which is what
        lets one handler on the container pause the poll for any input inside it.
      -->
      <div
        v-else-if="tab === 'Queues'"
        class="queue-cards"
        @focusin="focused"
        @focusout="editing = false"
      >
        <div v-if="queues.length === 0" class="queue-empty">
          No queues registered yet. The host ensures a `default` queue on boot.
        </div>
        <QueueCard v-for="q in queues" :key="q.name" :queue="q" @change="changed" />
      </div>
      <WorkersTab v-else />
    </div>

    <JobInspector :selected="selected" @close="closeDrawer" @change="changed" />
    <ConfirmModal />
  </div>
</template>
