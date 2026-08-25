/**
 * Which period a metrics section is looking at.
 *
 * The Timeline owned this and nothing else did: Resources, DB health and Per-queue metrics were
 * each hardcoded to the last hour, with no way to look at any other. That is fine for a glance and
 * useless for the question these panels exist to answer — *what did it look like when it broke*.
 *
 * The split is the one `timeline.ts` documents. A {@link ViewSpec} is what the operator asked for;
 * the buckets are what came back. Nothing derived from the response feeds back into the spec, so a
 * poll cannot retrigger its own fetch.
 */
import type { ComputedRef, Ref } from 'vue'
import { computed, ref } from 'vue'

import type { ViewSpec, Window } from './timeline'
import { DEFAULT_PRESET_IDX, PRESETS, resolveSpec } from './timeline'

/** What a section needs to ask for a period and to draw the control for it. */
export interface TimeWindow {
  /** What was asked for. Only user input writes it. */
  readonly spec: Ref<ViewSpec>
  /** Which preset button is lit, or `null` while a dragged window is pinned. */
  readonly activePreset: ComputedRef<number | null>
  /** Whether a window is pinned, which is what a reset is for. */
  readonly pinned: ComputedRef<boolean>
  /**
   * The concrete period to fetch, resolved against the clock **now**.
   *
   * A function rather than a computed: a rolling preset ends at the moment of the request, so
   * resolving it at render time would hand the fetcher a window that is already stale.
   */
  resolve(): Window
  pick(index: number): void
  reset(): void
}

/** A section's period, starting at `defaultPreset`. */
export function useTimeWindow(defaultPreset: number = DEFAULT_PRESET_IDX): TimeWindow {
  const spec = ref<ViewSpec>({ kind: 'preset', index: defaultPreset })
  return {
    spec,
    activePreset: computed(() => (spec.value.kind === 'preset' ? spec.value.index : null)),
    pinned: computed(() => spec.value.kind === 'pinned'),
    resolve: () => resolveSpec(spec.value, Date.now()),
    pick: (index) => {
      spec.value = { kind: 'preset', index }
    },
    // Back to the default rather than to whatever was picked before a zoom: after drilling into
    // five minutes, the hour you started from is no longer obviously the one you want back.
    reset: () => {
      spec.value = { kind: 'preset', index: defaultPreset }
    },
  }
}

/** The presets, re-exported so a section does not have to reach past this. */
export { PRESETS }
