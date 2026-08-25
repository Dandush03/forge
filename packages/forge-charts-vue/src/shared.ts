/**
 * State two or more charts hold in common.
 *
 * Ported from the `RwSignal<Option<usize>>` props on the Leptos `AreaChart`, with
 * one Vue-specific wrinkle that is the whole reason this module exists.
 */
import { reactive } from 'vue'

/**
 * A data index several charts share — a live hover, or a parked pin.
 *
 * The interface is `{ value }` rather than `Ref` on purpose. Vue unwraps a
 * top-level `ref` when a template reads it, so `:crosshair="myRef"` hands the
 * component a **number**, not the ref — the charts then each get a copy and stop
 * agreeing. A `reactive` object survives that, which is what {@link sharedIndex}
 * builds. A `Ref` still satisfies the type, for a consumer wiring it up in script.
 */
export interface SharedIndex {
  value: number | null
}

/** A shared index, safe to pass through a template. Starts at nothing hovered. */
export function sharedIndex(): SharedIndex {
  return reactive({ value: null as number | null })
}
