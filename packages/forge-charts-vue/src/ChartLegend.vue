<script setup lang="ts">
/**
 * The legend strip: one chip per series, a colour swatch that opens the native
 * picker, and a name that toggles the series in and out of the plot.
 *
 * Ported from `forge-charts::chart::Legend`.
 */
import { isHexColor } from './color'
import type { Series } from './series'

const props = defineProps<{
  /** The declared series, in draw order. */
  series: readonly Series[]
  /** `colorClass` → the hex the user picked for it. */
  overrides: Map<string, string>
  /** `colorClass` of every series a name-click has hidden. */
  hidden: Set<string>
}>()

/**
 * Take a colour the user picked.
 *
 * The value is gated before it is stored, not when it is rendered: a native
 * `<input type="color">` always emits `#rrggbb`, but a synthetic event carries
 * whatever its sender chose, and this value is bound for an inline `style`.
 */
function picked(colorClass: string, event: Event): void {
  const value = (event.target as HTMLInputElement).value
  if (!isHexColor(value)) {
    return
  }
  props.overrides.set(colorClass, value)
}

/** Show or hide one series. */
function toggled(colorClass: string): void {
  if (!props.hidden.delete(colorClass)) {
    props.hidden.add(colorClass)
  }
}
</script>

<template>
  <div class="charts-legend">
    <div
      v-for="s in props.series"
      :key="s.colorClass"
      class="charts-legend-item"
      :class="{ 'is-hidden': props.hidden.has(s.colorClass) }"
    >
      <label
        class="charts-legend-swatch"
        :for="`charts-color-${s.colorClass}`"
        title="Click to change color"
      >
        <span :class="`charts-legend-dot charts-series-${s.colorClass}`" />
        <!--
          The picker's initial value is a neutral fallback rather than the series'
          live colour: that colour lives in a CSS variable, and reading computed
          style is not reactive. The user picks from here.
        -->
        <input
          :id="`charts-color-${s.colorClass}`"
          class="charts-legend-color-input"
          type="color"
          value="#4262ff"
          @input="picked(s.colorClass, $event)"
        />
      </label>
      <span
        class="charts-legend-name"
        title="Click to show / hide this series"
        @click="toggled(s.colorClass)"
        >{{ s.name }}</span
      >
    </div>
  </div>
</template>
