<script setup lang="ts">
/**
 * The tooltip card: a heading, then one row per series with its colour dot, its name and its value.
 *
 * **This lives here because the CSS does.** `charts.css` has always shipped
 * `.charts-tooltip-card` and its parts, but no component to build one — so every consumer
 * hand-rolled a worse tooltip. The gallery's own demos ended up showing a bare timestamp, or a
 * number with no label beside it, while the panel that imports this library had a proper card. A
 * chart library that ships the styling and not the component gets exactly that outcome.
 *
 * The dot's colour comes from the series' own slot, so it matches the line it names without the
 * caller repeating a colour.
 */

/** One line of the card. */
export interface TooltipRow {
  /** What the series is called. */
  readonly label: string
  /** Already formatted — this component does not know what a value means. */
  readonly value: string
  /**
   * The series' `colorClass`, so the dot matches its line. Omit for a row that names no series —
   * a total, say.
   */
  readonly colorClass?: string
}

defineProps<{
  /** What the hovered point is: a timestamp, a category, whatever names it. */
  title: string
  rows: readonly TooltipRow[]
}>()
</script>

<template>
  <div class="charts-tooltip-card">
    <div class="charts-tooltip-date">{{ title }}</div>
    <div v-for="row in rows" :key="row.label" class="charts-tooltip-row">
      <span
        v-if="row.colorClass !== undefined"
        :class="`charts-tooltip-dot charts-series-${row.colorClass}`"
      />
      <span class="charts-tooltip-label">{{ row.label }}</span>
      <span class="charts-tooltip-value">{{ row.value }}</span>
    </div>
  </div>
</template>
