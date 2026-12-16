/**
 * The poller.
 *
 * Two of these assert the bugs the Leptos version carried and this one cannot: the
 * first fetch has to happen at mount rather than after the first cadence change,
 * and a cadence change must replace the timer rather than add one beside it.
 *
 * Fake timers throughout — a poller tested with real ones is a slow test that
 * flakes.
 */
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { Ref } from 'vue'
import { defineComponent, h, provide, ref } from 'vue'

import { POLL_INTERVAL, REFRESH_TICK } from '../src/panel/context'
import type { Poll, PollOptions } from '../src/panel/usePoll'
import { usePoll } from '../src/panel/usePoll'

beforeEach(() => {
  vi.useFakeTimers()
})

afterEach(() => {
  vi.useRealTimers()
})

/**
 * Mount a component that polls `fetcher`, exposing the result to the test.
 *
 * The context is provided by a *parent*: Vue's `inject` reads the parent's
 * provides, so a component cannot see what it provided itself.
 */
function harness<T>(
  fetcher: () => Promise<T>,
  options?: PollOptions,
  context?: { interval?: Ref<number>; tick?: Ref<number> },
): { poll: Poll<T>; unmount: () => void } {
  let poll!: Poll<T>
  const Child = defineComponent({
    setup() {
      poll = usePoll(fetcher, options)
      return () => h('div')
    },
  })
  const wrapper = mount(
    defineComponent({
      setup() {
        if (context?.interval) {
          provide(POLL_INTERVAL, context.interval)
        }
        if (context?.tick) {
          provide(REFRESH_TICK, context.tick)
        }
        return () => h(Child)
      },
    }),
  )
  return { poll, unmount: () => wrapper.unmount() }
}

/** Let the microtask queue drain, so an awaited fetch has settled. */
const settle = () => vi.advanceTimersByTimeAsync(0)

describe('usePoll', () => {
  it('fetches at mount, without waiting for a tick', async () => {
    // The Leptos version installed its first timer from an effect that runs after
    // render, so auto-refresh never started until the cadence changed.
    const fetcher = vi.fn().mockResolvedValue('first')
    const { poll } = harness(fetcher)
    await settle()
    expect(fetcher).toHaveBeenCalledTimes(1)
    expect(poll.data.value).toBe('first')
    expect(poll.loading.value).toBe(false)
  })

  it('re-fetches on the cadence', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher, { intervalMs: 1000 })
    await vi.advanceTimersByTimeAsync(3000)
    expect(fetcher).toHaveBeenCalledTimes(4)
  })

  it('replaces the timer on a cadence change rather than adding one', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    const interval = ref(1000)
    harness(fetcher, undefined, { interval })
    await vi.advanceTimersByTimeAsync(1000)
    const before = fetcher.mock.calls.length
    interval.value = 500
    await settle()
    await vi.advanceTimersByTimeAsync(1000)
    // Two ticks at the new cadence. A duplicate timer would give four.
    expect(fetcher.mock.calls.length - before).toBe(2)
  })

  it('stops entirely at a cadence of zero', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher, { intervalMs: 0 })
    await settle()
    await vi.advanceTimersByTimeAsync(10_000)
    expect(fetcher).toHaveBeenCalledTimes(1)
  })

  it('re-fetches when the refresh tick moves', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    const tick = ref(0)
    harness(fetcher, { intervalMs: 0 }, { tick })
    await settle()
    tick.value += 1
    await settle()
    expect(fetcher).toHaveBeenCalledTimes(2)
  })

  it('skips every tick while paused, then resumes on the cadence', async () => {
    const paused = ref(true)
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher, { paused, intervalMs: 1000 })
    await vi.advanceTimersByTimeAsync(3000)
    expect(fetcher, 'three ticks, all skipped').not.toHaveBeenCalled()
    paused.value = false
    await settle()
    expect(fetcher, 'un-pausing fetches at once').toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1000)
    expect(fetcher, 'and the timer resumes').toHaveBeenCalledTimes(2)
  })

  it('fetches the moment it is un-paused, without waiting out the timer', async () => {
    // A collapsed panel that stays empty for five seconds after being opened reads
    // as "no data" to whoever just asked to see it.
    const paused = ref(true)
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher, { paused, intervalMs: 60_000 })
    await settle()
    expect(fetcher).not.toHaveBeenCalled()
    paused.value = false
    await settle()
    expect(fetcher).toHaveBeenCalledTimes(1)
  })

  it('does not fetch again when it is paused', async () => {
    // CONTROL for the case above: only the un-pause direction fetches.
    const paused = ref(false)
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher, { paused, intervalMs: 60_000 })
    await settle()
    paused.value = true
    await settle()
    expect(fetcher).toHaveBeenCalledTimes(1)
  })

  it('keeps the last good value beside an error, rather than blanking', async () => {
    // A console that empties its tables the moment one request fails tells an
    // operator the queue is empty, exactly when they most need to know it is not.
    const fetcher = vi
      .fn()
      .mockResolvedValueOnce('good')
      .mockRejectedValueOnce(new Error('gone'))
    const { poll } = harness(fetcher, { intervalMs: 1000 })
    await settle()
    await vi.advanceTimersByTimeAsync(1000)
    expect(poll.data.value).toBe('good')
    expect(poll.error.value).toBe('gone')
  })

  it('clears the error once a fetch succeeds again', async () => {
    const fetcher = vi.fn().mockRejectedValueOnce(new Error('gone')).mockResolvedValue('back')
    const { poll } = harness(fetcher, { intervalMs: 1000 })
    await settle()
    expect(poll.error.value).toBe('gone')
    await vi.advanceTimersByTimeAsync(1000)
    expect(poll.error.value).toBeNull()
    expect(poll.data.value).toBe('back')
  })

  it('reports a thrown non-Error too', async () => {
    const { poll } = harness(() => Promise.reject('plain string'))
    await settle()
    expect(poll.error.value).toBe('plain string')
  })

  it('drops a slow response a newer one has overtaken', async () => {
    // Otherwise a 3s request against a 2s poll leaves the view showing whichever
    // finished last, which is not the same as the newest.
    let resolveSlow: (v: string) => void = () => {}
    const fetcher = vi
      .fn()
      .mockImplementationOnce(() => new Promise<string>((r) => (resolveSlow = r)))
      .mockResolvedValue('newer')
    const { poll } = harness(fetcher, { intervalMs: 1000 })
    await vi.advanceTimersByTimeAsync(1000)
    expect(poll.data.value).toBe('newer')
    resolveSlow('stale')
    await settle()
    expect(poll.data.value, 'the stale answer must not win').toBe('newer')
  })

  it('drops a slow failure a newer answer has overtaken', async () => {
    let rejectSlow: (cause: Error) => void = () => {}
    const fetcher = vi
      .fn()
      .mockImplementationOnce(() => new Promise<string>((_, reject) => (rejectSlow = reject)))
      .mockResolvedValue('newer')
    const { poll } = harness(fetcher, { intervalMs: 1000 })
    await vi.advanceTimersByTimeAsync(1000)
    rejectSlow(new Error('stale'))
    await settle()
    expect(poll.error.value, 'the stale failure must not show').toBeNull()
    expect(poll.data.value).toBe('newer')
  })

  it('refreshes on demand', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    const { poll } = harness(fetcher, { intervalMs: 0 })
    await settle()
    await poll.refresh()
    expect(fetcher).toHaveBeenCalledTimes(2)
  })

  it('stops polling once unmounted', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    const { unmount } = harness(fetcher, { intervalMs: 1000 })
    await settle()
    unmount()
    await vi.advanceTimersByTimeAsync(5000)
    expect(fetcher).toHaveBeenCalledTimes(1)
  })

  it('falls back to a default cadence with no panel context', async () => {
    const fetcher = vi.fn().mockResolvedValue(1)
    harness(fetcher)
    await vi.advanceTimersByTimeAsync(2000)
    expect(fetcher).toHaveBeenCalledTimes(2)
  })
})
