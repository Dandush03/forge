/**
 * Drag-to-zoom and the pinned crosshair.
 *
 * Split from `AreaChart.spec.ts` so neither file reaches the length where a reader
 * stops reading. Same stubbed plot box, same reasons.
 */
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import AreaChart from '../src/AreaChart.vue'
import { areaSeries } from '../src/series'

interface Row {
  t: string
  v: number
}

const SERIES = [areaSeries('Done', 'a')]
const N = 10

function chart(props: Record<string, unknown> = {}, slots: Record<string, string> = {}) {
  return mount(AreaChart<Row>, {
    props: {
      data: Array.from({ length: N }, (_, i) => ({ t: `t${i}`, v: i * 10 })),
      xLabel: (r: Row) => r.t,
      yValues: (r: Row) => [r.v],
      series: SERIES,
      ...props,
    },
    slots,
    attachTo: document.body,
  })
}

const RECT = { left: 100, top: 50, width: 400, height: 200, right: 500, bottom: 250, x: 100, y: 50 }

beforeEach(() => {
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
    ...RECT,
    toJSON: () => RECT,
  } as DOMRect)
})

afterEach(() => {
  vi.restoreAllMocks()
  document.body.innerHTML = ''
})

const xFor = (index: number) => RECT.left + (index / (N - 1)) * RECT.width

/** Press at `from`, drag to `to`, release. */
async function drag(w: ReturnType<typeof chart>, from: number, to: number) {
  const plot = w.find('.charts-plot-area')
  await plot.trigger('mousedown', { button: 0, clientX: xFor(from), clientY: 100 })
  await plot.trigger('mousemove', { clientX: xFor(to), clientY: 100 })
  await plot.trigger('mouseup', { clientX: xFor(to), clientY: 100 })
}

describe('drag-to-zoom, uncontrolled', () => {
  it('paints a band while the drag is in progress', async () => {
    const w = chart()
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(2), clientY: 100 })
    await plot.trigger('mousemove', { clientX: xFor(6), clientY: 100 })
    expect(w.find('rect.charts-zoom-band').exists()).toBe(true)
  })

  it('slices the chart to the dragged window and offers a reset', async () => {
    const w = chart()
    await drag(w, 2, 6)
    // Both ends of the window, not a fixed count: how many labels are drawn between them
    // depends on how wide the plot measured, and off-DOM that is zero.
    const ticks = w.findAll('.charts-x-tick').map((t) => t.text())
    expect(ticks.at(0)).toBe('t2')
    expect(ticks.at(-1)).toBe('t6')
    expect(w.find('button.charts-zoom-reset').exists()).toBe(true)
  })

  it('puts the whole range back on reset', async () => {
    const w = chart()
    await drag(w, 2, 6)
    await w.find('button.charts-zoom-reset').trigger('click')
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
    expect(w.findAll('.charts-x-tick').at(-1)?.text()).toBe('t9')
  })

  it('reports the original index to the tooltip after a zoom', async () => {
    // The window starts at 2, so the slice's first point is still row 2 — a tooltip
    // reading the display index would name the wrong row for the rest of the session.
    const w = chart({}, { tooltip: '<b>{{ params.index }}</b>' })
    await drag(w, 2, 6)
    await w.find('.charts-plot-area').trigger('mousemove', { clientX: RECT.left, clientY: 100 })
    expect(w.find('.charts-tooltip').text()).toBe('2')
  })

  it('zooms to a two-point window, the shortest drag that counts', async () => {
    // MIN_ZOOM_SPAN is 2: adjacent points are a window, one point is a click.
    const w = chart()
    await drag(w, 3, 4)
    expect(w.findAll('.charts-x-tick').map((t) => t.text())).toEqual(['t3', 't4'])
  })

  it('treats a press and release on one point as a click, not a zoom', async () => {
    const w = chart()
    await drag(w, 3, 3)
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
  })

  it('ignores a press with a button other than the left one', async () => {
    const w = chart()
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 2, clientX: xFor(1), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(8), clientY: 100 })
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
  })

  it('abandons a drag the cursor left mid-way', async () => {
    const w = chart()
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(1), clientY: 100 })
    await plot.trigger('mousemove', { clientX: xFor(8), clientY: 100 })
    await plot.trigger('mouseleave')
    expect(w.find('rect.charts-zoom-band').exists()).toBe(false)
    await plot.trigger('mouseup', { clientX: xFor(8), clientY: 100 })
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
  })
})

describe('drag-to-zoom, controlled', () => {
  it('reports the range and slices nothing', async () => {
    const onZoom = vi.fn()
    const w = chart({ onZoom })
    await drag(w, 2, 6)
    expect(onZoom).toHaveBeenCalledWith(2, 6)
    expect(w.findAll('.charts-x-tick').at(-1)?.text(), 'the consumer slices, not us').toBe('t9')
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
  })
})

describe('the pinned crosshair', () => {
  it('is off unless the consumer shares a pin', async () => {
    const w = chart()
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseleave')
    expect(w.findAll('.charts-crosshair')).toHaveLength(0)
  })

  it('parks a crosshair that survives the cursor leaving', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseleave')
    expect(pinned.value).toBe(4)
    expect(w.find('.charts-crosshair-pinned').exists()).toBe(true)
    expect(w.findAll('.charts-dot')).toHaveLength(1)
  })

  it('shows the pinned tooltip on a sibling the cursor never touched', async () => {
    const pinned = ref<number | null>(null)
    const one = chart({ pinned })
    const two = chart({ pinned }, { tooltip: '<b>{{ params.index }}</b>' })
    const plot = one.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    await two.vm.$nextTick()
    expect(two.find('.charts-tooltip-pinned').text()).toBe('4')
  })

  it('unpins on a second click at the same point', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    for (const _ of [0, 1]) {
      await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
      await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    }
    expect(pinned.value).toBeNull()
  })

  it('drops the pin on a click outside every chart', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    await w.vm.$nextTick()
    expect(pinned.value).toBeNull()
  })

  it('keeps the pin when the click landed in some chart’s plot', async () => {
    // CONTROL for the case above: sibling charts share the pin, so clicking one
    // must not dismiss what the other is showing.
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    plot.element.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    await w.vm.$nextTick()
    expect(pinned.value).toBe(4)
  })

  it('drops the pin on Escape', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await w.vm.$nextTick()
    expect(pinned.value).toBeNull()
  })

  it('ignores a key that is not Escape', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a' }))
    await w.vm.$nextTick()
    expect(pinned.value).toBe(4)
  })

  it('drops the pin when a zoom changes what the indices mean', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    await drag(w, 1, 8)
    expect(pinned.value).toBeNull()
  })

  it('stops listening once unmounted', async () => {
    const pinned = ref<number | null>(null)
    const w = chart({ pinned })
    const plot = w.find('.charts-plot-area')
    await plot.trigger('mousedown', { button: 0, clientX: xFor(4), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(4), clientY: 100 })
    pinned.value = 4
    w.unmount()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    expect(pinned.value, 'a dead chart must not still be clearing a live pin').toBe(4)
  })
})

describe('moving a zoomed window', () => {
  /** The x labels currently drawn, which is how the window shows itself. */
  const labels = (w: ReturnType<typeof chart>) =>
    w.findAll('.charts-x-tick').map((t) => t.text())

  it('offers steps and a scrubber only once zoomed', async () => {
    const w = chart()
    expect(w.find('.charts-window-controls').exists()).toBe(false)
    await drag(w, 1, 5)
    expect(w.findAll('.charts-zoom-step')).toHaveLength(2)
    expect(w.find('.charts-zoom-scrub').exists()).toBe(true)
  })

  it('steps the window later and back again', async () => {
    const w = chart()
    await drag(w, 0, 3)
    const start = labels(w)

    await w.findAll('.charts-zoom-step').at(1)!.trigger('click')
    await w.vm.$nextTick()
    expect(labels(w), 'later must move it').not.toEqual(start)

    await w.findAll('.charts-zoom-step').at(0)!.trigger('click')
    await w.vm.$nextTick()
    expect(labels(w), 'and earlier must bring it back').toEqual(start)
  })

  it('disables the step that has nowhere to go', async () => {
    const w = chart()
    await drag(w, 0, 3)
    // Hard against the start already.
    expect(w.findAll('.charts-zoom-step').at(0)!.attributes('disabled')).toBeDefined()
    expect(w.findAll('.charts-zoom-step').at(1)!.attributes('disabled')).toBeUndefined()
  })

  it('jumps the window with the scrubber', async () => {
    const w = chart()
    await drag(w, 0, 2)
    const start = labels(w)
    const scrub = w.find('.charts-zoom-scrub')
    await scrub.setValue(scrub.attributes('max')!)
    await w.vm.$nextTick()
    expect(labels(w)).not.toEqual(start)
  })

  it('reports a move instead of applying it, in controlled mode', async () => {
    const onZoom = vi.fn()
    const w = chart({ onZoom })
    // Controlled charts hold no window, so there is nothing for them to move — the page does it.
    await drag(w, 1, 5)
    expect(onZoom).toHaveBeenCalledWith(1, 5)
    expect(w.find('.charts-window-controls').exists()).toBe(false)
  })

  it('ignores a move reported while nothing is zoomed', async () => {
    // The controls only render when zoomed, so this cannot come from a button — it defends
    // against a child emitting an event that has gone stale.
    const w = chart()
    const body = w.findComponent({ name: 'ChartBody' })
    body.vm.$emit('pan', 'later')
    body.vm.$emit('seek', 4)
    await w.vm.$nextTick()
    expect(w.find('button.charts-zoom-reset').exists()).toBe(false)
  })

  it('ignores a step that has nowhere to go', async () => {
    const w = chart()
    await drag(w, 0, 3)
    const start = labels(w)
    // The button for this is disabled; emitting past it must still be a no-op.
    w.findComponent({ name: 'ChartBody' }).vm.$emit('pan', 'earlier')
    await w.vm.$nextTick()
    expect(labels(w)).toEqual(start)
  })
})
