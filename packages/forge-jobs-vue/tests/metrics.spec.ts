/**
 * The Overview's metric panels: the timeline, the two collapsible overlays, and
 * the per-queue cards.
 *
 * The collapsed-by-default cases matter for more than layout. Each of these
 * panels is several requests every five seconds, and the Rust's own comment is
 * that they must not run while nobody is looking at them.
 */
import { describe, expect, it } from 'vitest'

import DbHealthPanel from '../src/panel/DbHealthPanel.vue'
import ExpandableChart from '../src/panel/ExpandableChart.vue'
import MetricTooltip from '../src/panel/MetricTooltip.vue'
import OverlayCard from '../src/panel/OverlayCard.vue'
import OverviewTab from '../src/panel/OverviewTab.vue'
import PerQueueMetrics from '../src/panel/PerQueueMetrics.vue'
import ResourcesPanel from '../src/panel/ResourcesPanel.vue'
import TimelinePanel from '../src/panel/TimelinePanel.vue'
import { PRESETS } from '../src/panel/timeline'
import { sharedIndex } from '@dandush03/charts-vue'
import { mountPanel, processRow, queueRow, settle, stubClient, timelineBucket } from './harness'

/** One host's resource series over two buckets. */
const RESOURCES = [
  {
    host: 'h1',
    name: 'api-1',
    buckets: [
      {
        at: '2026-08-22T11:00:00Z',
        cpu_pct: 12.5,
        rss_bytes: 1024,
        disk_read_bytes: 0,
        disk_write_bytes: 0,
        disk_used_pct: 40,
      },
    ],
  },
]

const DB = [
  {
    host: 'h1',
    name: null,
    buckets: [
      {
        at: '2026-08-22T11:00:00Z',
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
      },
    ],
  },
]

describe('TimelinePanel', () => {
  async function timeline(over = {}) {
    const mounted = mountPanel(TimelinePanel, {}, stubClient(over))
    await settle(mounted.wrapper)
    return mounted
  }

  it('asks for the default preset’s window', async () => {
    const { client } = await timeline()
    expect(client.timeline).toHaveBeenCalledWith(
      expect.objectContaining({ bucket_secs: 60 }),
    )
  })

  it('totals the window in the header', async () => {
    const { wrapper } = await timeline({
      timeline: [
        timelineBucket({ enqueued: 3, completed: 2 }),
        timelineBucket({ at: '2026-08-22T11:01:00Z', enqueued: 1, failed: 1 }),
      ],
    })
    const header = wrapper.find('.queue-timeline-totals').text()
    expect(header).toContain('4 enqueued')
    expect(header).toContain('1 failed')
    expect(header).toContain('1m/bucket')
  })

  it('re-asks with a finer bucket when a shorter preset is picked', async () => {
    const { wrapper, client } = await timeline()
    await wrapper.findAll('.charts-period').at(0)!.trigger('click')
    await settle(wrapper)
    expect(client.timeline).toHaveBeenLastCalledWith(expect.objectContaining({ bucket_secs: 5 }))
  })

  it('marks the active preset, and offers no Reset until zoomed', async () => {
    const { wrapper } = await timeline()
    expect(wrapper.findAll('.charts-period').at(2)!.classes()).toContain('active')
    // Every preset and nothing else: the Reset only joins the row once a drag has zoomed.
    expect(wrapper.findAll('.charts-period').map((b) => b.text())).toEqual(
      PRESETS.map((p) => p.label),
    )
  })

  it('facets the four counts and keeps the two latency charts', async () => {
    const { wrapper } = await timeline({
      timeline: [timelineBucket({ enqueued: 1 }), timelineBucket({ at: '2026-08-22T11:01:00Z' })],
    })
    // One plot per count, plus processing and total latency.
    expect(wrapper.findAll('.queue-facet')).toHaveLength(4)
    expect(wrapper.findAll('svg.charts-svg')).toHaveLength(6)
    // A single-series facet draws no legend of its own — its heading names it.
    expect(wrapper.findAll('.queue-facet .charts-legend')).toHaveLength(0)
    expect(wrapper.findAll('.queue-facet-name').map((n) => n.text())).toEqual([
      'Enqueued',
      'Retried',
      'Completed',
      'Failed',
    ])
  })

  it('shows each facet its own total', async () => {
    const { wrapper } = await timeline({
      timeline: [
        timelineBucket({ enqueued: 3, failed: 1 }),
        timelineBucket({ at: '2026-08-22T11:01:00Z', enqueued: 4 }),
      ],
    })
    expect(wrapper.findAll('.queue-facet-total').map((t) => t.text())).toEqual(['7', '0', '0', '1'])
  })

  it('surfaces a load failure', async () => {
    const { wrapper } = await timeline({ timeline: () => Promise.reject(new Error('down')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('Timeline load failed: down')
  })
})

describe('the collapsible overlay panels', () => {
  it('do not poll while collapsed', async () => {
    // Five charts of per-host rollup every five seconds is real work to ask for
    // when nobody is looking.
    const resources = mountPanel(ResourcesPanel, {}, stubClient())
    await settle(resources.wrapper)
    expect(resources.client.resourceSeries).not.toHaveBeenCalled()

    const db = mountPanel(DbHealthPanel, {}, stubClient())
    await settle(db.wrapper)
    expect(db.client.dbSeries).not.toHaveBeenCalled()
  })

  it('fetch and draw once opened', async () => {
    const { wrapper, client } = mountPanel(
      ResourcesPanel,
      {},
      stubClient({ resourceSeries: RESOURCES }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(client.resourceSeries).toHaveBeenCalled()
    expect(wrapper.findAll('.queue-metrics-card')).toHaveLength(5)
  })

  it('draw four cards of DB health', async () => {
    const { wrapper } = mountPanel(DbHealthPanel, {}, stubClient({ dbSeries: DB }))
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(wrapper.findAll('.queue-metrics-card')).toHaveLength(4)
  })

  it('collapse again on a second click', async () => {
    const { wrapper } = mountPanel(ResourcesPanel, {}, stubClient({ resourceSeries: RESOURCES }))
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-perqueue-body').exists()).toBe(false)
  })

  it('name the core count the CPU axis is normalised against', async () => {
    const { wrapper } = mountPanel(ResourcesPanel, {}, stubClient())
    await settle(wrapper)
    expect(wrapper.find('.queue-metrics-sub').text()).toMatch(/% of \d+ cores/)
  })

  it('surface a load failure', async () => {
    const { wrapper } = mountPanel(
      ResourcesPanel,
      {},
      stubClient({ resourceSeries: () => Promise.reject(new Error('rollup gone')) }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('rollup gone')

    const db = mountPanel(
      DbHealthPanel,
      {},
      stubClient({ dbSeries: () => Promise.reject(new Error('no pool')) }),
    )
    await settle(db.wrapper)
    await db.wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(db.wrapper)
    expect(db.wrapper.find('.queue-panel-err').text()).toContain('no pool')
  })
})

describe('PerQueueMetrics', () => {
  it('does not poll while collapsed', async () => {
    const { wrapper, client } = mountPanel(PerQueueMetrics, { queues: [queueRow()] })
    await settle(wrapper)
    expect(client.metricSeries).not.toHaveBeenCalled()
  })

  it('asks once per queue, and draws three charts for each', async () => {
    const { wrapper, client } = mountPanel(
      PerQueueMetrics,
      { queues: [queueRow({ name: 'default' }), queueRow({ name: 'mail' })] },
      stubClient({
        metricSeries: [
          {
            at: '2026-08-22T11:00:00Z',
            enqueued: 1,
            completed: 1,
            failed: 0,
            proc_p50_ms: 1,
            proc_p95_ms: 2,
            proc_p99_ms: 3,
            total_p50_ms: 4,
            total_p95_ms: 5,
            total_p99_ms: 6,
          },
        ],
      }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(client.metricSeries).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('.queue-metrics-card')).toHaveLength(2)
    expect(wrapper.findAll('svg.charts-svg')).toHaveLength(6)
  })

  it('surfaces a failure from any one queue', async () => {
    const { wrapper } = mountPanel(
      PerQueueMetrics,
      { queues: [queueRow()] },
      stubClient({ metricSeries: () => Promise.reject(new Error('no rollup')) }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-perqueue-head').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('no rollup')
  })
})

describe('OverviewTab', () => {
  it('totals every queue’s counts, and renames failed to retrying', async () => {
    const { wrapper } = mountPanel(OverviewTab, {
      queues: [
        queueRow({
          counts: { pending: 1, scheduled: 0, in_progress: 0, done: 0, failed: 2, dead: 0 },
        }),
        queueRow({
          name: 'mail',
          counts: { pending: 4, scheduled: 0, in_progress: 0, done: 0, failed: 0, dead: 1 },
        }),
      ],
    })
    await settle(wrapper)
    const chips = wrapper.findAll('.queue-summary .queue-chip').map((c) => c.text())
    expect(chips[0]).toBe('5pending')
    expect(chips[4]).toBe('2retrying')
  })

  it('lists every live process across every queue', async () => {
    const { wrapper } = mountPanel(OverviewTab, {
      queues: [
        queueRow({ processes: [processRow()] }),
        queueRow({ name: 'mail', processes: [processRow({ process_id: 'p2', current_job_id: 'j' })] }),
      ],
    })
    await settle(wrapper)
    const rows = wrapper.findAll('.queue-procs-table tbody tr')
    expect(rows).toHaveLength(2)
    expect(rows.at(0)!.text()).toContain('idle')
    expect(rows.at(1)!.text()).toContain('j')
  })

  it('says when nothing is running', async () => {
    const { wrapper } = mountPanel(OverviewTab, { queues: [] })
    await settle(wrapper)
    expect(wrapper.find('.queue-overview-procs .queue-empty').text()).toBe(
      'No worker processes are running.',
    )
  })
})

describe('MetricTooltip', () => {
  it('renders a dot, a label and a value per row', async () => {
    const { wrapper } = mountPanel(MetricTooltip, {
      at: '2026-08-22T11:00:00Z',
      rows: [{ label: 'p50', colorClass: 'p50', value: '4ms' }],
    })
    expect(wrapper.find('.charts-tooltip-dot').classes()).toContain('queue-series-p50')
    expect(wrapper.find('.charts-tooltip-value').text()).toBe('4ms')
  })
})

describe('ExpandableChart', () => {
  it('renders inline at the compact height, and taller in the modal', async () => {
    const { wrapper } = mountPanel(
      {
        components: { ExpandableChart },
        template: `<ExpandableChart label="CPU"><template #default="{ height }"><i class="h">{{ height }}</i></template></ExpandableChart>`,
      },
      {},
    )
    await settle(wrapper)
    expect(wrapper.find('.h').text()).toBe('180')
    await wrapper.find('.queue-chart-expand').trigger('click')
    await settle(wrapper)
    const heights = wrapper.findAll('.h').map((h) => Number(h.text()))
    expect(heights).toHaveLength(2)
    expect(heights[1]).toBeGreaterThan(180)
  })

  it('closes on the × and on the scrim', async () => {
    const { wrapper } = mountPanel({
      components: { ExpandableChart },
      template: `<ExpandableChart label="CPU"><template #default="{ height }"><i class="h">{{ height }}</i></template></ExpandableChart>`,
    })
    await settle(wrapper)
    await wrapper.find('.queue-chart-expand').trigger('click')
    await wrapper.find('.queue-chart-modal-close').trigger('click')
    expect(wrapper.find('.queue-chart-modal').exists()).toBe(false)
    await wrapper.find('.queue-chart-expand').trigger('click')
    await wrapper.find('.queue-chart-scrim').trigger('click')
    expect(wrapper.find('.queue-chart-modal').exists()).toBe(false)
  })
})

describe('OverlayCard', () => {
  it('labels the tooltip rows by worker, in palette order', async () => {
    const { wrapper } = mountPanel(OverlayCard, {
      label: 'CPU %',
      workers: [
        { host: 'h1', name: 'api-1' },
        { host: 'h2', name: 'api-2' },
      ],
      data: [{ at: '2026-08-22T11:00:00Z', vals: [10, 20] }],
      yFormat: (v: number) => `${v}%`,
      valueFormat: (v: number) => `${v}%`,
      crosshair: sharedIndex(),
      pinned: sharedIndex(),
    })
    await settle(wrapper)
    expect(wrapper.find('svg.charts-svg').exists()).toBe(true)
    expect(wrapper.findAll('.charts-legend-name').map((n) => n.text())).toEqual([
      'api-1',
      'api-2',
    ])
  })
})
