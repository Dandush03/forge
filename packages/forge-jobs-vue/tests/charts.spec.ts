/**
 * The tooltips and the drag-to-zoom, driven through the real chart.
 *
 * `getBoundingClientRect` is stubbed because happy-dom reports every box as zero,
 * and every pixel-to-index call would resolve to the same point. The chart's own
 * suite covers the geometry; what is under test here is the panel's side — which
 * numbers land in the card, and what a committed drag asks the backend for.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import PerQueueCard from '../src/panel/PerQueueCard.vue'
import TimelinePanel from '../src/panel/TimelinePanel.vue'
import { AreaChart, sharedIndex } from '@dandush03/charts-vue'
import { mountPanel, settle, stubClient, timelineBucket } from './harness'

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

/** Ten minutes of buckets, each a minute apart, with distinguishable numbers. */
function tenBuckets() {
  return Array.from({ length: 10 }, (_, i) =>
    timelineBucket({
      at: new Date(Date.parse('2026-08-22T11:00:00Z') + i * 60_000).toISOString(),
      enqueued: i,
      retried: i * 2,
      completed: i * 3,
      failed: i * 4,
      processing_p50_ms: i * 100,
      processing_p95_ms: i * 200,
      processing_p99_ms: i * 300,
      total_p50_ms: i * 1000,
      total_p95_ms: i * 2000,
      total_p99_ms: i * 3000,
    }),
  )
}

/** The client x that lands on `index` of ten points across {@link RECT}. */
const xFor = (index: number) => RECT.left + (index / 9) * RECT.width

/**
 * The plots, by what they are rather than by position.
 *
 * The four count facets come first, then processing and total latency. A global nth-index breaks
 * the moment the layout changes — which is exactly what faceting just did.
 */
const FACET_PLOTS = '.queue-facet .charts-plot-area'
const LATENCY_PLOTS = '.queue-metrics-row .charts-plot-area'

describe('the timeline’s tooltips', () => {
  async function timeline(over = {}) {
    const mounted = mountPanel(TimelinePanel, {}, stubClient({ timeline: tenBuckets(), ...over }))
    await settle(mounted.wrapper)
    return mounted
  }

  it('notes when relay queues are shown at a minute resolution', async () => {
    const plain = await timeline()
    expect(plain.wrapper.find('.queue-timeline-totals').text()).not.toContain('1-minute')
    const fine = await timeline({
      timeline: [timelineBucket({ completed: 9, aggregate_minute_resolution: true })],
    })
    const note = fine.wrapper.find('.queue-timeline-totals .queue-metrics-sub')
    expect(note.text()).toBe('· delete-on-success queues at 1-minute resolution')
    expect(note.attributes('title')).toContain('per-minute totals')
  })

  it('names the four counts on the throughput chart', async () => {
    const { wrapper } = await timeline()
    await wrapper
      .findAll(FACET_PLOTS)
      .at(0)!
      .trigger('mousemove', { clientX: xFor(3), clientY: 100 })
    await settle(wrapper)
    const card = wrapper.findAll('.charts-tooltip-card').at(0)!
    expect(card.findAll('.charts-tooltip-label').map((l) => l.text())).toEqual([
      'Enqueued',
      'Retried',
      'Completed',
      'Failed',
    ])
    expect(card.findAll('.charts-tooltip-value').map((v) => v.text())).toEqual(['3', '6', '9', '12'])
  })

  it('reads processing latency as a duration', async () => {
    const { wrapper } = await timeline()
    await wrapper
      .findAll(LATENCY_PLOTS)
      .at(0)!
      .trigger('mousemove', { clientX: xFor(5), clientY: 100 })
    await settle(wrapper)
    const card = wrapper.find('.charts-tooltip-card')
    expect(card.findAll('.charts-tooltip-label').map((l) => l.text())).toEqual(['p50', 'p95', 'p99'])
    expect(card.findAll('.charts-tooltip-value').map((v) => v.text())).toEqual([
      '500ms',
      '1s',
      '1s 500ms',
    ])
  })

  it('reads total latency from its own fields', async () => {
    const { wrapper } = await timeline()
    await wrapper
      .findAll(LATENCY_PLOTS)
      .at(1)!
      .trigger('mousemove', { clientX: xFor(2), clientY: 100 })
    await settle(wrapper)
    expect(
      wrapper.find('.charts-tooltip-card').findAll('.charts-tooltip-value').map((v) => v.text()),
    ).toEqual(['2s', '4s', '6s'])
  })

  it('moves the crosshair on all three charts at once', async () => {
    // They share one bucket list, so an index is the same instant on each — which is what makes
    // reading a count facet against latency possible. Six plots, six crosshairs.
    const { wrapper } = await timeline()
    await wrapper
      .findAll(FACET_PLOTS)
      .at(0)!
      .trigger('mousemove', { clientX: xFor(4), clientY: 100 })
    await settle(wrapper)
    expect(wrapper.findAll('.charts-crosshair')).toHaveLength(6)
  })
})

describe('the timeline’s drag-to-zoom', () => {
  async function timeline() {
    const mounted = mountPanel(TimelinePanel, {}, stubClient({ timeline: tenBuckets() }))
    await settle(mounted.wrapper)
    return mounted
  }

  /** Press at `from`, move to `to`, release, on the nth plot. */
  async function drag(wrapper: Awaited<ReturnType<typeof timeline>>['wrapper'], nth: number, from: number, to: number) {
    const plot = wrapper.findAll('.charts-plot-area').at(nth)!
    await plot.trigger('mousedown', { button: 0, clientX: xFor(from), clientY: 100 })
    await plot.trigger('mousemove', { clientX: xFor(to), clientY: 100 })
    await plot.trigger('mouseup', { clientX: xFor(to), clientY: 100 })
    await settle(wrapper)
  }

  it('re-asks for the dragged window, whole, at a finer resolution', async () => {
    const { wrapper, client } = await timeline()
    await drag(wrapper, 0, 2, 5)
    expect(client.timeline).toHaveBeenLastCalledWith({
      // Bucket 2 starts the window; bucket 5 is included whole, so the end is one
      // bucket past its own anchor.
      from: '2026-08-22T11:02:00.000Z',
      to: '2026-08-22T11:06:00.000Z',
      bucket_secs: 5,
    })
  })

  it('keeps the window when the drag names buckets a refresh has removed', async () => {
    const { wrapper, client } = await timeline()
    const asked = client.timeline.mock.calls.length
    // The generic component's props do not survive `findComponent`'s types.
    const { onZoom } = wrapper.findComponent(AreaChart).props() as {
      onZoom: (from: number, to: number) => void
    }
    onZoom(50, 60)
    await settle(wrapper)
    expect(client.timeline.mock.calls).toHaveLength(asked)
    expect(wrapper.findAll('.charts-period').some((b) => b.text() === 'Reset')).toBe(false)
  })

  it('offers a Reset once zoomed, and returns to the default preset', async () => {
    const { wrapper, client } = await timeline()
    await drag(wrapper, 0, 2, 5)
    // Found by its label, not its index — adding a preset must not move this assertion.
    const reset = wrapper.findAll('.charts-period').find((b) => b.text() === 'Reset')!
    expect(reset).toBeDefined()
    await reset.trigger('click')
    await settle(wrapper)
    expect(client.timeline).toHaveBeenLastCalledWith(
      expect.objectContaining({ bucket_secs: 60 }),
    )
    expect(wrapper.findAll('.charts-period').at(2)!.classes()).toContain('active')
  })

  it('zooms from a latency chart too', async () => {
    const { wrapper, client } = await timeline()
    await drag(wrapper, 1, 0, 3)
    expect(client.timeline).toHaveBeenLastCalledWith(
      expect.objectContaining({ from: '2026-08-22T11:00:00.000Z' }),
    )
  })

  it('drops the crosshair when the window changes, so no pin names the wrong instant', async () => {
    const { wrapper } = await timeline()
    await wrapper
      .findAll(FACET_PLOTS)
      .at(0)!
      .trigger('mousemove', { clientX: xFor(4), clientY: 100 })
    await settle(wrapper)
    expect(wrapper.findAll('.charts-crosshair').length).toBeGreaterThan(0)
    await wrapper.findAll('.charts-period').at(0)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.findAll('.charts-crosshair')).toHaveLength(0)
  })
})

describe('a per-queue card’s tooltips', () => {
  const buckets = Array.from({ length: 5 }, (_, i) => ({
    at: new Date(Date.parse('2026-08-22T11:00:00Z') + i * 60_000).toISOString(),
    enqueued: i,
    completed: i * 2,
    failed: i * 3,
    proc_p50_ms: i * 100,
    proc_p95_ms: i * 200,
    proc_p99_ms: i * 300,
    total_p50_ms: i * 1000,
    total_p95_ms: i * 2000,
    total_p99_ms: i * 3000,
  }))

  async function card() {
    const mounted = mountPanel(PerQueueCard, {
      name: 'default',
      buckets,
      crosshair: sharedIndex(),
      pinned: sharedIndex(),
    })
    await settle(mounted.wrapper)
    return mounted
  }

  /** Hover the nth of the card's three charts, at index `i` of five points. */
  async function hover(wrapper: Awaited<ReturnType<typeof card>>['wrapper'], nth: number, i: number) {
    await wrapper
      .findAll('.charts-plot-area')
      .at(nth)!
      .trigger('mousemove', { clientX: RECT.left + (i / 4) * RECT.width, clientY: 100 })
    await settle(wrapper)
  }

  it('reads processing latency as a duration', async () => {
    const { wrapper } = await card()
    await hover(wrapper, 0, 2)
    expect(
      wrapper.find('.charts-tooltip-card').findAll('.charts-tooltip-value').map((v) => v.text()),
    ).toEqual(['200ms', '400ms', '600ms'])
  })

  it('reads total latency from its own fields', async () => {
    const { wrapper } = await card()
    await hover(wrapper, 1, 2)
    expect(
      wrapper.find('.charts-tooltip-card').findAll('.charts-tooltip-value').map((v) => v.text()),
    ).toEqual(['2s', '4s', '6s'])
  })

  it('reads throughput as plain counts', async () => {
    const { wrapper } = await card()
    await hover(wrapper, 2, 3)
    const card_ = wrapper.find('.charts-tooltip-card')
    expect(card_.findAll('.charts-tooltip-label').map((l) => l.text())).toEqual([
      'Enqueued',
      'Completed',
      'Failed',
    ])
    expect(card_.findAll('.charts-tooltip-value').map((v) => v.text())).toEqual(['3', '6', '9'])
  })
})
