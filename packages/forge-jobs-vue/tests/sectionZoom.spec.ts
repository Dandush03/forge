/**
 * One window per section.
 *
 * Every chart in Resources and DB health shares a crosshair, so they have to share a domain: with
 * a private zoom per card, the same index meant a different instant on each chart and the panel
 * contradicted itself — one card showing 16:14–16:34 while its neighbours showed the whole hour.
 *
 * `getBoundingClientRect` is stubbed for the same reason as in `charts.spec.ts`: happy-dom reports
 * every box as zero, so a drag would resolve every pixel to the same index.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import DbHealthPanel from '../src/panel/DbHealthPanel.vue'
import PerQueueMetrics from '../src/panel/PerQueueMetrics.vue'
import ResourcesPanel from '../src/panel/ResourcesPanel.vue'
import { mountPanel, queueRow, settle, stubClient } from './harness'

const RECT = { left: 100, top: 50, width: 400, height: 200, right: 500, bottom: 250, x: 100, y: 50 }
const N = 20

beforeEach(() => {
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue({
    ...RECT,
    toJSON: () => RECT,
  } as DOMRect)
})

afterEach(() => {
  vi.restoreAllMocks()
})

/**
 * `n` buckets a minute apart, for one host.
 *
 * Every value varies with the bucket index. A constant draws the same flat line in every window,
 * so "moving the window changed what is drawn" could not be observed — the assertion would pass
 * for a broken implementation and fail for a working one.
 */
function hostSeries(fields: Record<string, number>) {
  return [
    {
      host: 'h1',
      name: 'api-0',
      buckets: Array.from({ length: N }, (_, i) => ({
        at: new Date(Date.parse('2026-08-22T11:00:00Z') + i * 60_000).toISOString(),
        ...Object.fromEntries(
          Object.entries(fields).map(([key, base]) => [key, base + i * (base || 1)]),
        ),
      })),
    },
  ]
}

const RESOURCES = hostSeries({
  cpu_pct: 12,
  rss_bytes: 1024,
  disk_read_bytes: 0,
  disk_write_bytes: 0,
  disk_used_pct: 40,
})

const DB = hostSeries({
  read_p50_ms: 1,
  read_p95_ms: 2,
  read_p99_ms: 3,
  reads_per_min: 10,
  write_p50_ms: 4,
  write_p95_ms: 5,
  write_p99_ms: 6,
  writes_per_min: 20,
  pool_active: 2,
  pool_idle: 3,
  pool_max: 5,
  pool_used_pct: 40,
  db_size_bytes: 100,
  wal_bytes: 10,
})

/** Per-queue fetches one series per queue, so its buckets are shaped differently. */
const METRICS = Array.from({ length: N }, (_, i) => ({
  at: new Date(Date.parse('2026-08-22T11:00:00Z') + i * 60_000).toISOString(),
  enqueued: i,
  completed: i * 2,
  failed: i * 3,
  proc_p50_ms: i * 10,
  proc_p95_ms: i * 20,
  proc_p99_ms: i * 30,
  total_p50_ms: i * 100,
  total_p95_ms: i * 200,
  total_p99_ms: i * 300,
}))

const PANELS = [
  { name: 'Resources', component: ResourcesPanel, stub: { resourceSeries: RESOURCES }, cards: 5, props: {} },
  { name: 'DB health', component: DbHealthPanel, stub: { dbSeries: DB }, cards: 4, props: {} },
  {
    // Its charts had no `on-zoom` at all, so each of the six zoomed its own copy while sharing a
    // crosshair — the desync the other two were fixed for, and this one was not.
    name: 'Per-queue metrics',
    component: PerQueueMetrics,
    stub: { metricSeries: METRICS },
    cards: 6,
    props: { queues: [queueRow({ name: 'default' }), queueRow({ name: 'mail' })] },
  },
] as const

/** Open the panel and let it fetch. */
async function opened(panel: (typeof PANELS)[number]) {
  const mounted = mountPanel(panel.component, panel.props, stubClient(panel.stub))
  await settle(mounted.wrapper)
  await mounted.wrapper.find('.queue-perqueue-head').trigger('click')
  await settle(mounted.wrapper)
  return mounted
}

/** Drag across the nth plot, from index `from` to index `to` of {@link N}. */
async function drag(
  wrapper: Awaited<ReturnType<typeof opened>>['wrapper'],
  nth: number,
  from: number,
  to: number,
) {
  const x = (i: number) => RECT.left + (i / (N - 1)) * RECT.width
  const plot = wrapper.findAll('.charts-plot-area').at(nth)!
  await plot.trigger('mousedown', { button: 0, clientX: x(from), clientY: 100 })
  await plot.trigger('mousemove', { clientX: x(to), clientY: 100 })
  await plot.trigger('mouseup', { clientX: x(to), clientY: 100 })
  await settle(wrapper)
}

for (const panel of PANELS) {
  describe(`${panel.name}: the section owns the window`, () => {
    it('draws every card over the full range to start with', async () => {
      const { wrapper } = await opened(panel)
      expect(wrapper.findAll('.charts-plot-area')).toHaveLength(panel.cards)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(false)
      // The period buttons are always offered; it is the *window* that starts unpinned.
      expect(wrapper.findAll('.charts-period').length).toBeGreaterThan(0)
    })

    it('a drag on one card narrows every card, not just that one', async () => {
      const { wrapper } = await opened(panel)
      const before = wrapper
        .findAll('path.charts-area')
        .map((p) => p.attributes('d'))
      await drag(wrapper, 0, 4, 12)

      const after = wrapper.findAll('path.charts-area').map((p) => p.attributes('d'))
      expect(after).toHaveLength(before.length)
      for (const [i, d] of after.entries()) {
        expect(d, `card ${i} must have been re-sliced too`).not.toBe(before[i])
      }
    })

    it('offers a reset once zoomed, and it restores every card', async () => {
      const { wrapper } = await opened(panel)
      const before = wrapper.find('path.charts-area').attributes('d')
      await drag(wrapper, 0, 4, 12)
      const reset = wrapper.find('.charts-zoom-reset')
      expect(reset.exists()).toBe(true)

      await reset.trigger('click')
      await settle(wrapper)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(false)
      expect(wrapper.find('path.charts-area').attributes('d')).toBe(before)
    })

    it('drops the crosshair and the pin, which a new window invalidates', async () => {
      // An index means a different instant once the window moves, so a parked marker would be
      // pointing at the wrong moment on every chart in the section.
      const { wrapper } = await opened(panel)
      await wrapper
        .findAll('.charts-plot-area')
        .at(0)!
        .trigger('mousemove', { clientX: RECT.left + 200, clientY: 100 })
      await settle(wrapper)
      expect(wrapper.findAll('.charts-crosshair').length).toBeGreaterThan(0)

      await drag(wrapper, 0, 4, 12)
      expect(wrapper.findAll('.charts-crosshair')).toHaveLength(0)
    })

    it('a click that is not a drag leaves the window alone', async () => {
      // CONTROL: only a real drag re-scopes the section. Otherwise every stray click would.
      const { wrapper } = await opened(panel)
      await drag(wrapper, 0, 6, 6)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(false)
    })
  })
}

for (const panel of PANELS) {
  describe(`${panel.name}: navigating the window`, () => {
    it('offers steps and a scrubber once a window is pinned', async () => {
      const { wrapper } = await opened(panel)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(false)
      await drag(wrapper, 0, 4, 12)
      expect(wrapper.findAll('.charts-zoom-step')).toHaveLength(2)
    })

    it('steps the window without emptying the charts', async () => {
      // The window moves in merged-row indices; a step that clamps against the wrong total slides
      // it past the end and every chart falls back to "No data in window".
      const { wrapper } = await opened(panel)
      await drag(wrapper, 0, 4, 12)
      const before = wrapper.find('path.charts-area').attributes('d')

      await wrapper.findAll('.charts-zoom-step').at(1)!.trigger('click')
      await settle(wrapper)

      expect(wrapper.findAll('.charts-empty'), 'the step must not empty the section').toHaveLength(0)
      expect(wrapper.find('path.charts-area').attributes('d')).not.toBe(before)
    })

    it('and every chart in the section steps together', async () => {
      const { wrapper } = await opened(panel)
      await drag(wrapper, 0, 4, 12)
      const before = wrapper.findAll('path.charts-area').map((p) => p.attributes('d'))
      await wrapper.findAll('.charts-zoom-step').at(1)!.trigger('click')
      await settle(wrapper)
      const after = wrapper.findAll('path.charts-area').map((p) => p.attributes('d'))
      for (const [i, d] of after.entries()) {
        expect(d, `card ${i}`).not.toBe(before[i])
      }
    })

    it('scrubs to a distant window', async () => {
      const { wrapper } = await opened(panel)
      await drag(wrapper, 0, 2, 6)
      const before = wrapper.find('path.charts-area').attributes('d')
      const scrub = wrapper.find('.charts-zoom-scrub')
      await scrub.setValue(scrub.attributes('max')!)
      await settle(wrapper)
      expect(wrapper.findAll('.charts-empty')).toHaveLength(0)
      expect(wrapper.find('path.charts-area').attributes('d')).not.toBe(before)
    })
  })
}

for (const panel of PANELS) {
  describe(`${panel.name}: picking a period`, () => {
    it('asks the host for the period that was picked', async () => {
      const { wrapper, client } = await opened(panel)
      const route = Object.keys(panel.stub)[0] as 'resourceSeries' | 'dbSeries' | 'metricSeries'
      const asked = () => {
        const call = client[route].mock.calls.at(-1)![0] as { from: string; to: string }
        return (Date.parse(call.to) - Date.parse(call.from)) / 1000
      }
      const hour = asked()
      expect(hour, 'the default period is an hour').toBe(3600)

      // The first preset is five minutes.
      await wrapper.findAll('.charts-period').at(0)!.trigger('click')
      await settle(wrapper)
      expect(asked(), 'a shorter preset must be refetched, not sliced').toBe(300)
    })

    it('drops any pinned window when the period changes', async () => {
      // The window is in bucket indices, and a new period means new buckets — so the old indices
      // point somewhere they were never meant to.
      const { wrapper } = await opened(panel)
      await drag(wrapper, 0, 4, 12)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(true)

      await wrapper.findAll('.charts-period').at(0)!.trigger('click')
      await settle(wrapper)
      expect(wrapper.find('.charts-window-controls').exists()).toBe(false)
    })
  })
}
