<script setup lang="ts">
/**
 * The period buttons — 5m through 7d — and a reset while a dragged window is pinned.
 *
 * **In the chart library, not the panel.** It started life inside the Timeline, which was the only
 * section that had one; three other sections were stuck on the last hour, and so was every chart a
 * consumer built themselves. A list of labelled spans is not panel-specific, and keeping it there
 * is why nothing else could offer one.
 *
 * It renders buttons and reports which was pressed. What a period *means* — a range to fetch, a
 * slice of what is already loaded — is the caller's business.
 */

/** One button: what it says, and how long it covers. */
export interface Period {
  readonly label: string
  readonly secs: number
}

defineProps<{
  presets: readonly Period[]
  /** Which button is lit, or `null` while a window is pinned. */
  active: number | null
  /** Whether to offer a way back to the default period. */
  pinned: boolean
}>()

const emit = defineEmits<{ pick: [index: number]; reset: [] }>()
</script>

<template>
  <div class="charts-periods">
    <button
      v-for="(preset, index) in presets"
      :key="preset.label"
      class="charts-period"
      type="button"
      :class="{ active: active === index }"
      @click.stop="emit('pick', index)"
    >
      {{ preset.label }}
    </button>
    <button
      v-if="pinned"
      class="charts-period"
      type="button"
      title="Clear the zoom and return to the default period"
      @click.stop="emit('reset')"
    >
      Reset
    </button>
  </div>
</template>
