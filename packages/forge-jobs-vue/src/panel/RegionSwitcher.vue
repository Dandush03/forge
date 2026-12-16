<script setup lang="ts">
/**
 * One panel, several servers: a tab per region above a {@link QueuePanel}.
 *
 * Each region is its own `forge-jobs-api` server — its own database, its own
 * capabilities — so nothing is merged here: picking a region **remounts** the
 * panel against that region's client. Cross-region totals belong to the metrics
 * pipeline (Prometheus with a `region` label per target), not to the panel.
 *
 * Every attribute not declared here — `v-model:tab`, `v-model:selected` — is passed
 * to the panel.
 *
 * ```vue
 * <RegionSwitcher v-model="region" :regions="[
 *   { id: 'us-east', label: 'US East', client: createQueueClient(httpTransport('/us/forge')) },
 *   { id: 'eu-west', label: 'EU West', client: createQueueClient(httpTransport('/eu/forge')) },
 * ]" />
 * ```
 */
import { computed, ref } from 'vue'

import type { QueueClient } from '../api/client'
import QueuePanel from './QueuePanel.vue'
import RegionScope from './RegionScope.vue'

/** One server the switcher can show. */
export interface QueueRegion {
  /** Stable key; also what `v-model` holds. */
  readonly id: string
  /** What the tab says. */
  readonly label: string
  /** That region's client. */
  readonly client: QueueClient
}

defineOptions({ inheritAttrs: false })

const props = defineProps<{
  regions: readonly QueueRegion[]
  /** The selected region's id. The first region when absent or unknown. */
  modelValue?: string | null
}>()

const emit = defineEmits<{ 'update:modelValue': [id: string] }>()

/** The switcher's own choice, used when the host does not bind one. */
const own = ref<string | null>(null)

const current = computed<QueueRegion | undefined>(
  () =>
    props.regions.find((r) => r.id === (props.modelValue ?? own.value)) ?? props.regions[0],
)

function pick(id: string): void {
  own.value = id
  emit('update:modelValue', id)
}
</script>

<template>
  <div class="queue-regions">
    <nav class="queue-region-switcher" aria-label="Region">
      <span>Region</span>
      <button
        v-for="region in regions"
        :key="region.id"
        class="queue-region-tab"
        type="button"
        :class="{ 'is-active': region.id === current?.id }"
        :aria-pressed="region.id === current?.id"
        @click="pick(region.id)"
      >
        {{ region.label }}
      </button>
    </nav>
    <RegionScope v-if="current" :key="current.id" :client="current.client">
      <QueuePanel v-bind="$attrs" />
    </RegionScope>
  </div>
</template>
