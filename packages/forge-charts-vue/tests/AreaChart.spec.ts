/**
 * The chart as mounted: what it renders, and what the mouse does to it.
 *
 * `getBoundingClientRect` is stubbed because happy-dom reports every box as zero,
 * which would make every pixel-to-index call resolve to the same point and quietly
 * turn the interaction tests into assertions about nothing.
 */
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import AreaChart from '../src/AreaChart.vue'
import { areaSeries } from '../src/series'

const SERIES = [areaSeries('Done', 'a'), areaSeries('Failed', 'b')]

interface Row {
  t: string
  done: number
  failed: number
}

/** Ten points, rising. */
function rows(n = 10): Row[] {
  return Array.from({ length: n }, (_, i) => ({ t: `t${i}`, done: i * 10, failed: i }))
}

/** The chart, with whatever props the case overrides. */
function chart(props: Record<string, unknown> = {}, slots: Record<string, string> = {}) {
  return mount(AreaChart<Row>, {
    props: {
      data: rows(),
      xLabel: (r: Row) => r.t,
      yValues: (r: Row) => [r.done, r.failed],
      series: SERIES,
      ...props,
    },
    slots,
    attachTo: document.body,
  })
}

/** A plot 400px wide starting at x=100, so a client x maps to a knowable index. */
const RECT = { left: 100, top: 50, width: 400, height: 200, right: 500, bottom: 250, x: 100, y: 50 }

beforeEach(() => {
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
    ...RECT,
    toJSON: () => RECT,
  } as DOMRect)
})

afterEach(() => {
  vi.restoreAllMocks()
})

/** The client x that lands on `index` of `n` points across {@link RECT}. */
function xFor(index: number, n = 10): number {
  return RECT.left + (index / (n - 1)) * RECT.width
}

describe('rendering', () => {
  it('draws an area and a line for every series', () => {
    const w = chart()
    expect(w.findAll('path.charts-area')).toHaveLength(2)
    expect(w.findAll('path.charts-line')).toHaveLength(2)
  })

  it('carries the height as a CSS variable on the root', () => {
    expect(chart({ height: 240 }).attributes('style')).toContain('--charts-height: 240px')
  })

  it('shows the legend by default and hides it on request', () => {
    expect(chart().findAll('.charts-legend-item')).toHaveLength(2)
    expect(chart({ legend: false }).find('.charts-legend').exists()).toBe(false)
  })

  it('shows the placeholder rather than empty axes when there is no data', () => {
    const w = chart({ data: [] })
    expect(w.find('.charts-empty').exists()).toBe(true)
    // A bare pair of axes reads as a chart that failed; the state says what happened instead. Its
    // wording is asserted in "the three states" below.
    expect(w.find('svg.charts-svg').exists()).toBe(false)
  })

  it('merges a consumer class onto the root', () => {
    expect(chart({ class: 'my-chart' }).classes()).toContain('my-chart')
  })

  it('labels the y axis through the supplied formatter', () => {
    const w = chart({ yFormat: (v: number) => `${v}ms` })
    expect(w.find('.charts-y-tick').text()).toMatch(/ms$/)
  })
})

describe('the legend', () => {
  it('hides a series when its name is clicked, and rescales the axis', async () => {
    const w = chart()
    const before = w.findAll('.charts-y-tick').at(0)?.text()
    await w.findAll('.charts-legend-name')[0]!.trigger('click')
    expect(w.findAll('path.charts-area')).toHaveLength(1)
    expect(w.findAll('.charts-legend-item')[0]!.classes()).toContain('is-hidden')
    expect(w.findAll('.charts-y-tick').at(-1)?.text()).not.toBe(before)
  })

  it('shows it again on a second click', async () => {
    const w = chart()
    await w.findAll('.charts-legend-name')[0]!.trigger('click')
    await w.findAll('.charts-legend-name')[0]!.trigger('click')
    expect(w.findAll('path.charts-area')).toHaveLength(2)
  })

  it('applies a colour the picker emits', async () => {
    const w = chart()
    const input = w.findAll('input[type="color"]')[0]!
    ;(input.element as HTMLInputElement).value = '#ff0000'
    await input.trigger('input')
    expect(w.attributes('style')).toContain('--charts-series-a: #ff0000')
    expect(w.attributes('style')).toContain('--charts-series-a-soft: rgba(255, 0, 0, 0.45)')
  })

  it('refuses a value that is not a colour', async () => {
    // CONTROL for the case above: the same event, a payload instead of a colour.
    //
    // The value is forced past the element's own getter rather than assigned,
    // because a native colour input normalises anything it does not understand to
    // `#000000` — which is exactly why the browser is not the thing being trusted
    // here. The threat is an event whose target lies about its value.
    const w = chart()
    const input = w.findAll('input[type="color"]')[0]!
    Object.defineProperty(input.element, 'value', {
      value: 'red; background: url(http://evil/)',
      configurable: true,
    })
    await input.trigger('input')
    expect(w.attributes('style')).toBe('--charts-height: 320px;')
  })
})

describe('hovering', () => {
  it('draws a crosshair and one dot per series where the cursor is', async () => {
    const w = chart()
    await w.find('.charts-plot-area').trigger('mousemove', { clientX: xFor(5), clientY: 100 })
    expect(w.findAll('.charts-crosshair')).toHaveLength(1)
    expect(w.findAll('.charts-dot')).toHaveLength(2)
  })

  it('clears both when the cursor leaves', async () => {
    const w = chart()
    await w.find('.charts-plot-area').trigger('mousemove', { clientX: xFor(5), clientY: 100 })
    await w.find('.charts-plot-area').trigger('mouseleave')
    expect(w.findAll('.charts-crosshair')).toHaveLength(0)
    expect(w.findAll('.charts-dot')).toHaveLength(0)
  })

  it('renders the tooltip slot with the hovered row’s index', async () => {
    const w = chart({}, { tooltip: '<b>row {{ params.index }}</b>' })
    await w.find('.charts-plot-area').trigger('mousemove', { clientX: xFor(3), clientY: 100 })
    expect(w.find('.charts-tooltip').text()).toBe('row 3')
  })

  it('draws no tooltip when the consumer filled no slot', async () => {
    // The crosshair still tracks — the card is what the slot gates.
    const w = chart()
    await w.find('.charts-plot-area').trigger('mousemove', { clientX: xFor(3), clientY: 100 })
    expect(w.find('.charts-tooltip').exists()).toBe(false)
    expect(w.find('.charts-crosshair').exists()).toBe(true)
  })

  it('moves the crosshair on a sibling sharing the hover', async () => {
    const shared = ref<number | null>(null)
    const one = chart({ crosshair: shared })
    const two = chart({ crosshair: shared })
    await one.find('.charts-plot-area').trigger('mousemove', { clientX: xFor(7), clientY: 100 })
    await two.vm.$nextTick()
    expect(shared.value).toBe(7)
    expect(two.find('.charts-crosshair').exists()).toBe(true)
  })
})

describe('the three states', () => {
  it('shows a skeleton while the first fetch is in flight', () => {
    // "Nothing yet" and "nothing at all" are different answers, and a blank rectangle for either
    // reads as a chart that failed to draw.
    const w = chart({ data: [], loading: true })
    expect(w.find('.charts-skeleton').exists()).toBe(true)
    expect(w.find('.charts-empty').exists()).toBe(false)
    // Named for a screen reader; the sweep says it to everyone else.
    expect(w.find('.charts-skeleton').attributes('role')).toBe('status')
  })

  it('names the empty state once the answer is in', () => {
    const w = chart({ data: [] })
    expect(w.find('.charts-skeleton').exists()).toBe(false)
    expect(w.find('.charts-empty-title').text()).toBe('Nothing in this window')
    expect(w.find('.charts-empty-hint').text()).toBe('Try a longer period, or clear the zoom.')
    expect(w.find('.charts-empty svg.charts-icon').exists()).toBe(true)
  })

  it('lets the caller say what to try instead', () => {
    const w = mount(AreaChart<Row>, {
      props: {
        data: [],
        xLabel: (r: Row) => r.t,
        yValues: (r: Row) => [r.done, r.failed],
        series: SERIES,
      },
      slots: { empty: 'No workers have reported yet.' },
    })
    expect(w.find('.charts-empty-hint').text()).toBe('No workers have reported yet.')
  })

  it('draws the plot rather than a skeleton once there is data', () => {
    // A poll that is refreshing must not blank a chart that already has something to show.
    const w = chart({ loading: true })
    expect(w.find('.charts-skeleton').exists()).toBe(false)
    expect(w.findAll('path.charts-area')).toHaveLength(2)
  })
})
