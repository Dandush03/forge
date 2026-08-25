/**
 * One window across every chart in a metrics section.
 *
 * **Why a composable and not three copies.** Resources, DB health and Per-queue metrics each need
 * the same thing: the charts share a crosshair, so they must share a domain or the same index means
 * a different instant on each. It was written out twice, and the third — Per-queue — was missed
 * entirely, so its six charts each zoomed a private copy while still sharing the marker. Three
 * copies is how that happens.
 *
 * The window is in **bucket indices**, not timestamps: the charts are drawn from merged rows and
 * an index is what a drag, a crosshair and a slider all speak in.
 */
import type { ComputedRef, Ref } from 'vue'
import { computed, ref } from 'vue'

import { panZoom, seekZoom } from '@dandush03/charts-vue'

/** A window over the fetched buckets, or `null` for all of them. */
export interface SectionWindow {
  readonly window: Ref<{ from: number; to: number } | null>
  /** Where it starts and how far it could start — what a scrubber needs. */
  readonly at: ComputedRef<{ start: number; furthest: number }>
  /** Whether it can move each way. The same call that would move it, so the two cannot disagree. */
  readonly canPan: ComputedRef<{ earlier: boolean; later: boolean }>
  /** Pin a window from a drag. */
  zoom(from: number, to: number): void
  /** Step to the neighbouring window. */
  pan(direction: 'earlier' | 'later'): void
  /** Jump to a chosen start. */
  seek(fromIndex: number): void
  /** Back to the whole period. */
  reset(): void
  /** Trim a section's rows to the window. */
  slice<T>(rows: readonly T[]): T[]
}

/**
 * A section's window.
 *
 * `total` is a getter rather than a number because it comes from whatever the last poll returned,
 * and `onChange` fires whenever the window moves — every caller has markers to drop, since an
 * index means a different instant once the window has moved.
 */
export function useSectionWindow(total: () => number, onChange: () => void): SectionWindow {
  const window = ref<{ from: number; to: number } | null>(null)

  /** The current window as the chart library's own shape, or `null`. */
  const range = () => {
    const w = window.value
    return w === null ? null : { fromIndex: w.from, toIndex: w.to }
  }

  /** Apply a moved range and drop the markers it invalidates. */
  const applied = (moved: { fromIndex: number; toIndex: number } | null) => {
    if (moved !== null) {
      onChange()
      window.value = { from: moved.fromIndex, to: moved.toIndex }
    }
  }

  return {
    window,
    at: computed(() => {
      const w = window.value
      return w === null
        ? { start: 0, furthest: 0 }
        : { start: w.from, furthest: Math.max(total() - (w.to - w.from + 1), 0) }
    }),
    canPan: computed(() => {
      const current = range()
      return current === null
        ? { earlier: false, later: false }
        : {
            earlier: panZoom(current, total(), 'earlier') !== null,
            later: panZoom(current, total(), 'later') !== null,
          }
    }),
    zoom: (from, to) => {
      onChange()
      window.value = { from, to }
    },
    pan: (direction) => {
      const current = range()
      applied(current === null ? null : panZoom(current, total(), direction))
    },
    seek: (fromIndex) => {
      const current = range()
      applied(current === null ? null : seekZoom(current, total(), fromIndex))
    },
    reset: () => {
      onChange()
      window.value = null
    },
    slice: (rows) => {
      const w = window.value
      return w === null ? [...rows] : rows.slice(w.from, w.to + 1)
    },
  }
}
