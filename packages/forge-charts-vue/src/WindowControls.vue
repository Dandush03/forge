<script setup lang="ts">
/**
 * Navigation for a zoomed window: step back, reset, step forward, and a scrubber to jump.
 *
 * **One implementation, three consumers.** The chart uses it when it owns its own zoom; a page that
 * drives the chart in controlled mode uses it because *it* owns the window; and the panel's metric
 * sections use it because the section owns one window across several charts. Written inline in each
 * of those, the three would drift — and two of them had no navigation at all, so a reader who
 * zoomed in could only reset and start again.
 *
 * The step buttons are for the adjacent stretch; the scrubber is for a distant one. Both are
 * needed: eight presses of an arrow is not how anyone reaches an hour away.
 */
import { computed } from 'vue'

import ChartIcon from './ChartIcon.vue'

const props = withDefaults(
  defineProps<{
    /** Where the window starts, in indices of the whole series. */
    start: number
    /** The furthest start the window could have. `0` means it fills the data and cannot move. */
    furthest: number
    canEarlier: boolean
    canLater: boolean
    /** Hide the reset when the owner has its own way back — the gallery labels it "Show all". */
    showReset?: boolean
  }>(),
  // Spelled out because Vue casts an absent boolean prop to `false`, which silently hid the reset
  // for every consumer that did not pass it.
  { showReset: true },
)

const emit = defineEmits<{
  pan: [direction: 'earlier' | 'later']
  seek: [fromIndex: number]
  reset: []
}>()

/** There is nowhere to scrub to when the window already spans everything. */
const scrubbable = computed(() => props.furthest > 0)
</script>

<template>
  <div class="charts-window-controls">
    <button
      class="charts-zoom-step"
      type="button"
      title="Earlier"
      aria-label="Show the previous window"
      :disabled="!canEarlier"
      @click="emit('pan', 'earlier')"
    >
      <ChartIcon name="chevron-left" />
    </button>
    <input
      v-if="scrubbable"
      class="charts-zoom-scrub"
      type="range"
      min="0"
      :max="furthest"
      :value="start"
      aria-label="Move the visible window through the series"
      @input="emit('seek', Number(($event.target as HTMLInputElement).value))"
    />
    <button
      class="charts-zoom-step"
      type="button"
      title="Later"
      aria-label="Show the next window"
      :disabled="!canLater"
      @click="emit('pan', 'later')"
    >
      <ChartIcon name="chevron-right" />
    </button>
    <button
      v-if="showReset"
      class="charts-zoom-reset"
      type="button"
      title="Reset zoom"
      @click="emit('reset')"
    >
      <ChartIcon name="reset" :size="13" />
      Reset zoom
    </button>
  </div>
</template>
