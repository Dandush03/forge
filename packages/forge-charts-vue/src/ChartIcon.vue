<script setup lang="ts">
/**
 * The icon set, inline.
 *
 * **Why not an icon package.** The design brief asks for a modern outline set and, in the same
 * breath, for no giant icon dependencies. Eight paths is not a dependency. It also keeps the two
 * ports honest: a Leptos consumer can copy these `d` attributes, where it could not copy an npm
 * package.
 *
 * Geometry follows Lucide's 24-unit grid and stroke conventions, so adding a ninth icon later
 * matches without redrawing the first eight. One family, never mixed.
 *
 * `currentColor` and `aria-hidden` throughout: an icon beside a label is decoration, and the label
 * is what a screen reader should read. An icon-only control carries its own `aria-label` on the
 * button, not here.
 */
import { computed } from 'vue'

/** The icons this library draws. Named for what they mean, not what they look like. */
export type IconName =
  | 'chevron-left'
  | 'chevron-right'
  | 'chevron-down'
  | 'expand'
  | 'close'
  | 'reset'
  | 'warning'
  | 'check'
  | 'empty'

/** Lucide-derived geometry on a 24-unit grid. */
const PATHS: Record<IconName, string> = {
  'chevron-left': 'M15 18l-6-6 6-6',
  'chevron-right': 'M9 18l6-6-6-6',
  'chevron-down': 'M6 9l6 6 6-6',
  expand: 'M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7',
  close: 'M18 6 6 18M6 6l12 12',
  reset: 'M3 12a9 9 0 1 0 3-6.7M3 4v5h5',
  warning: 'M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0zM12 9v4M12 17h.01',
  check: 'M20 6 9 17l-5-5',
  empty: 'M22 12h-6l-2 3h-4l-2-3H2M5.5 5.1 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.5-6.9A2 2 0 0 0 16.8 4H7.2a2 2 0 0 0-1.7 1.1z',
}

const props = withDefaults(defineProps<{ name: IconName; size?: number }>(), { size: 16 })

const path = computed(() => PATHS[props.name])
</script>

<template>
  <svg
    class="charts-icon"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    focusable="false"
  >
    <path :d="path" />
  </svg>
</template>
