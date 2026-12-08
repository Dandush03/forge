<script setup lang="ts">
/**
 * One region's panel context: its client, its own confirmer, cadence and tick.
 *
 * What {@link provideQueuePanel} does for an app, done for a subtree, so a page can
 * hold one panel per region. `RegionSwitcher` keys it by region, so a switch
 * unmounts the old scope and mounts a fresh one — the panel captures its client
 * when it mounts, and a client swapped underneath it would keep polling the
 * region the operator just left.
 */
import { provide, ref } from 'vue'

import type { QueueClient } from '../api/client'
import { CONFIRMER, POLL_INTERVAL, QUEUE_CLIENT, REFRESH_TICK, createConfirmer } from './context'

const props = defineProps<{ client: QueueClient }>()

provide(QUEUE_CLIENT, props.client)
provide(CONFIRMER, createConfirmer())
provide(POLL_INTERVAL, ref(2000))
provide(REFRESH_TICK, ref(0))
</script>

<template>
  <slot />
</template>
