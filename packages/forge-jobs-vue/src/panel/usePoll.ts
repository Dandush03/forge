/**
 * One live view's data: fetched on mount, on a timer, and whenever something
 * elsewhere in the panel changed the queue.
 *
 * Ported from the timer dance every Leptos tab repeats — `set_interval_with_handle`
 * into a `StoredValue`, cleared and reinstalled on a cadence change, plus an
 * `Effect` on the refresh tick. Two bugs in that code are fixed here by
 * construction rather than by comment:
 *
 * - the first timer was installed by an effect that runs *after* render, so
 *   auto-refresh never started until the operator changed the cadence;
 * - a cadence change could install a second timer beside the first.
 *
 * A `watch` with `immediate: true` on one interval slot cannot do either.
 */
import type { Ref } from 'vue'
import { inject, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { POLL_INTERVAL, REFRESH_TICK } from './context'

/** What a polled view exposes to its template. */
export interface Poll<T> {
  /** The most recent successful value, or `null` before the first one lands. */
  readonly data: Readonly<Ref<T | null>>
  /** Why the last attempt failed, or `null`. Kept alongside stale data, not instead of it. */
  readonly error: Readonly<Ref<string | null>>
  /** True until the first attempt settles. Distinguishes "loading" from "empty". */
  readonly loading: Readonly<Ref<boolean>>
  /** Fetch now, outside the timer. */
  refresh: () => Promise<void>
}

/** Everything a caller may vary about a poll. */
export interface PollOptions {
  /**
   * Skip a tick. Used by the queue cards, where applying fresh rows mid-edit
   * rebuilds the inputs and wipes a half-typed value.
   */
  readonly paused?: Ref<boolean>
  /** Override the panel-wide cadence, in ms. Tables poll slower than charts. */
  readonly intervalMs?: Ref<number> | number
}

/**
 * Poll `fetcher`.
 *
 * The error is held *beside* the last good value rather than replacing it: a
 * console that blanks its tables the moment one request fails tells an operator
 * the queue is empty, at exactly the moment they most need to know it is not.
 */
export function usePoll<T>(fetcher: () => Promise<T>, options: PollOptions = {}): Poll<T> {
  const data = shallowRef<T | null>(null)
  const error = ref<string | null>(null)
  const loading = ref(true)
  const panelInterval = inject(POLL_INTERVAL, ref(2000))
  const tick = inject(REFRESH_TICK, ref(0))
  const cadence =
    typeof options.intervalMs === 'number'
      ? ref(options.intervalMs)
      : (options.intervalMs ?? panelInterval)

  let timer: ReturnType<typeof setInterval> | null = null
  /**
   * Bumped per call. A slow response that lands after a newer one started is
   * dropped — without this, a 3-second request and a 2-second poll leave the view
   * showing whichever finished last, which is not the same as the newest.
   */
  let generation = 0

  async function refresh(): Promise<void> {
    if (options.paused?.value === true) {
      return
    }
    const mine = ++generation
    try {
      const value = await fetcher()
      if (mine === generation) {
        data.value = value
        error.value = null
      }
    } catch (cause) {
      if (mine === generation) {
        error.value = cause instanceof Error ? cause.message : String(cause)
      }
    } finally {
      if (mine === generation) {
        loading.value = false
      }
    }
  }

  function stop(): void {
    if (timer !== null) {
      clearInterval(timer)
      timer = null
    }
  }

  // `flush: 'sync'` on both: a cadence change should replace the timer the moment
  // the operator picks it, and a mutation elsewhere should refetch now rather than
  // at the next render — neither is a render concern, and deferring them is what
  // makes "I changed the dropdown and nothing happened" a bug report.
  watch(
    cadence,
    (ms) => {
      stop()
      if (ms > 0) {
        timer = setInterval(() => void refresh(), ms)
      }
    },
    { immediate: true, flush: 'sync' },
  )

  watch(tick, () => void refresh(), { flush: 'sync' })

  // Un-pausing fetches at once. A collapsed panel that waits out its five-second
  // timer after being opened shows an empty chart to somebody who just asked to
  // see it — which reads as "no data" rather than "not fetched yet".
  const { paused } = options
  if (paused !== undefined) {
    watch(paused, (isPaused) => {
      if (!isPaused) {
        void refresh()
      }
    })
  }

  void refresh()
  onScopeDispose(stop)

  return { data, error, loading, refresh }
}
