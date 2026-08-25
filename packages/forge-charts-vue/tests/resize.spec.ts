/**
 * The chart re-thins its x labels when its plot changes width.
 *
 * A `ResizeObserver`, not a window-resize listener: a foldable opening, a phone rotating and a
 * collapsed panel expanding all change the plot's width, and only one of those fires a resize on
 * `window`. The stub here captures the callback so a test can hand the chart a width, which
 * happy-dom otherwise reports as zero for everything.
 */
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import AreaChart from '../src/AreaChart.vue'
import { areaSeries } from '../src/series'

interface Row {
  t: string
  v: number
}

/** Every observer built during a test, with the callback each was given. */
let observers: { cb: ResizeObserverCallback; observed: Element[]; disconnected: boolean }[] = []

beforeEach(() => {
  observers = []
  vi.stubGlobal(
    'ResizeObserver',
    class {
      private readonly record: (typeof observers)[number]
      constructor(cb: ResizeObserverCallback) {
        this.record = { cb, observed: [], disconnected: false }
        observers.push(this.record)
      }
      observe(el: Element) {
        this.record.observed.push(el)
      }
      disconnect() {
        this.record.disconnected = true
      }
      unobserve() {}
    },
  )
})

afterEach(() => {
  vi.unstubAllGlobals()
})

/**
 * A chart over 40 points, so there is something to thin.
 *
 * Awaited: the plot is a template ref, so it is null while `setup` runs and the effect that starts
 * observing only gets its element on the tick after mount.
 */
async function chart() {
  const wrapper = mount(AreaChart<Row>, {
    props: {
      data: Array.from({ length: 40 }, (_, i) => ({ t: `t${i}`, v: i })),
      xLabel: (r: Row) => r.t,
      yValues: (r: Row) => [r.v],
      series: [areaSeries('A', 'a')],
    },
    attachTo: document.body,
  })
  await wrapper.vm.$nextTick()
  return wrapper
}

/** Report a width to the chart, as the browser would. */
async function report(wrapper: Awaited<ReturnType<typeof chart>>, width: number) {
  const observer = observers.at(-1)
  observer?.cb([{ contentRect: { width } } as ResizeObserverEntry], {} as ResizeObserver)
  await wrapper.vm.$nextTick()
}

describe('the plot width observer', () => {
  it('watches the plot area itself', async () => {
    const wrapper = await chart()
    expect(observers).toHaveLength(1)
    expect(observers[0]!.observed[0]).toBe(wrapper.find('.charts-plot-area').element)
  })

  it('shows the fewest labels until it has been measured', async () => {
    // Erring low is deliberate: a first frame with too few labels is invisible, one with too many
    // is the overlap this exists to prevent.
    expect((await chart()).findAll('.charts-x-tick')).toHaveLength(2)
  })

  it('draws more labels as the plot gets wider', async () => {
    const wrapper = await chart()
    await report(wrapper, 250)
    const narrow = wrapper.findAll('.charts-x-tick').length
    await report(wrapper, 800)
    const wide = wrapper.findAll('.charts-x-tick').length
    expect(narrow).toBeGreaterThanOrEqual(2)
    expect(wide).toBeGreaterThan(narrow)
  })

  it('and fewer again when it shrinks — a foldable closing', async () => {
    const wrapper = await chart()
    await report(wrapper, 900)
    const wide = wrapper.findAll('.charts-x-tick').length
    await report(wrapper, 248)
    expect(wrapper.findAll('.charts-x-tick').length).toBeLessThan(wide)
  })

  it('treats a report of nothing as unmeasured rather than crashing', async () => {
    const wrapper = await chart()
    observers.at(-1)?.cb([], {} as ResizeObserver)
    await wrapper.vm.$nextTick()
    expect(wrapper.findAll('.charts-x-tick')).toHaveLength(2)
  })

  it('stops observing when the chart goes away', async () => {
    const wrapper = await chart()
    wrapper.unmount()
    expect(observers[0]!.disconnected).toBe(true)
  })

  it('never observes nothing: an empty chart has no plot to watch', async () => {
    const empty = mount(AreaChart<Row>, {
      props: {
        data: [],
        xLabel: (r: Row) => r.t,
        yValues: (r: Row) => [r.v],
        series: [areaSeries('A', 'a')],
      },
    })
    await empty.vm.$nextTick()
    expect(observers.at(-1)?.observed ?? []).toHaveLength(0)
  })
})
