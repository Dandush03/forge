<script setup lang="ts">
/**
 * The panel's confirmation dialog.
 *
 * Ported from `forge-jobs-ui::confirm`. See {@link Confirmer} for why this is a
 * div and not `window.confirm`.
 */
import { useConfirmer } from './context'

const { pending } = useConfirmer()

function cancel(): void {
  pending.value = null
}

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
    <div class="queue-confirm-scrim" @click="cancel" />
    <div class="queue-confirm" role="dialog" aria-modal="true">
      <p class="queue-confirm-msg">{{ pending.message }}</p>
      <div class="queue-confirm-actions">
        <button class="queue-confirm-cancel" type="button" @click="cancel">Cancel</button>
        <button class="queue-confirm-go" type="button" @click="go">
          {{ pending.confirmLabel }}
        </button>
      </div>
    </div>
  </template>
</template>
