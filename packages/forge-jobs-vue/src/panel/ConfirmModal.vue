<script setup lang="ts">
/**
 * The panel's confirmation dialog.
 *
 * Ported from `forge-jobs-ui::confirm`. See {@link Confirmer} for why this is a
 * div and not `window.confirm`.
 */
import { computed, ref } from 'vue'

import { useConfirmer } from './context'
import { useOverlay } from './focus'

const { pending } = useConfirmer()
const dialog = ref<HTMLElement | null>(null)

function cancel(): void {
  pending.value = null
}

useOverlay({
  open: computed(() => pending.value !== null),
  root: dialog,
  close: cancel,
  // Cancel, not the affirmative button. Every one of these guards something
  // destructive, and the reflexive Return that follows an unexpected modal must
  // not be the one that runs it.
  initial: '.queue-confirm-cancel',
})

/**
 * Take, then run.
 *
 * Cleared before the action fires so a fast double-click cannot run a destructive
 * bulk delete twice.
 */
function go(): void {
  const request = pending.value
  if (request === null) {
    return
  }
  pending.value = null
  request.onConfirm()
}
</script>

<template>
  <template v-if="pending">
    <button class="queue-confirm-scrim" type="button" aria-label="Cancel confirmation" @click="cancel" />
    <div
      ref="dialog"
      class="queue-confirm"
      role="dialog"
      aria-modal="true"
      aria-labelledby="forge-confirm-message"
      tabindex="-1"
    >
      <p id="forge-confirm-message" class="queue-confirm-msg">{{ pending.message }}</p>
      <div class="queue-confirm-actions">
        <button class="queue-confirm-cancel" type="button" @click="cancel">Cancel</button>
        <button class="queue-confirm-go" type="button" @click="go">
          {{ pending.confirmLabel }}
        </button>
      </div>
    </div>
  </template>
</template>
