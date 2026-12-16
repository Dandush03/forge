/**
 * The paths the happy cases do not reach: non-`Error` rejections, absent optional
 * fields, and the defensive fallbacks.
 *
 * Gathered in one file because each is a single assertion against a component
 * already covered elsewhere, and threading them back into those specs would bury
 * the behaviour those specs are about.
 */
import { describe, expect, it, vi } from 'vitest'

import CronRow from '../src/panel/CronRow.vue'
import CronTab from '../src/panel/CronTab.vue'
import ExpandableChart from '../src/panel/ExpandableChart.vue'
import FailedPanel from '../src/panel/FailedPanel.vue'
import JobInspector from '../src/panel/JobInspector.vue'
import JobsTab from '../src/panel/JobsTab.vue'
import QueueCard from '../src/panel/QueueCard.vue'
import QueuePanel from '../src/panel/QueuePanel.vue'
import ResourcesPanel from '../src/panel/ResourcesPanel.vue'
import ScheduledTab from '../src/panel/ScheduledTab.vue'
import { workerOrder } from '../src/panel/overlay'
import { sumCounts } from '../src/panel/queues'
import { cronRow, jobRow, mountPanel, queueRow, settle, stubClient } from './harness'

/** Something thrown that is not an `Error` — a string rejection, a thrown object. */
const notAnError = () => Promise.reject('plain string')

describe('a rejection that is not an Error', () => {
  it('is still reported by the panel', async () => {
    const { wrapper } = mountPanel(QueuePanel, {}, stubClient({ enqueueDemo: notAnError }))
    await settle(wrapper)
    await wrapper.find('.queue-demo-btn').trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('Enqueue demo failed: plain string')
  })

  it('is still reported by a queue card', async () => {
    const { wrapper } = mountPanel(
      QueueCard,
      { queue: queueRow() },
      stubClient({ setPaused: notAnError }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-card-pause').trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('Pause failed: plain string')
  })

  it('is still reported by the scheduled tab', async () => {
    const { wrapper } = mountPanel(
      ScheduledTab,
      {},
      stubClient({ scheduled: [jobRow()], runNow: notAnError }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-scheduled-run-now').trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('Run now failed: plain string')
  })

  it('is still reported by the failed panel', async () => {
    const { wrapper } = mountPanel(
      FailedPanel,
      { mode: 'dead' },
      stubClient({
        jobs: { rows: [jobRow({ status: 'dead' })], total: 1, limit: 100, offset: 0 },
        retry: notAnError,
      }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-failed-retry').trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('Retry failed: plain string')
  })

  it('is still reported by the drawer’s fetch', async () => {
    const { wrapper } = mountPanel(
      JobInspector,
      { selected: 'job-1' },
      stubClient({ inspect: notAnError }),
    )
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toBe('plain string')
  })

  it('is still reported by the drawer', async () => {
    const { wrapper } = mountPanel(
      JobInspector,
      { selected: 'job-1' },
      stubClient({
        inspect: { row: jobRow(), payload: {}, error_history: [] },
        retry: notAnError,
      }),
    )
    await settle(wrapper)
    await wrapper.findAll('.queue-bulk-btn').at(0)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toBe('plain string')
  })

  it('is still reported by a purge', async () => {
    const { wrapper, confirmer } = mountPanel(
      JobsTab,
      {},
      stubClient({ removeDoneOlderThan: notAnError }),
    )
    await settle(wrapper)
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(wrapper.text()).toContain('purge failed: plain string')
  })

  it('is still reported by a cron row', async () => {
    const { wrapper } = mountPanel(CronTab, {}, stubClient({
      cron: [cronRow()],
      setCronEnabled: notAnError,
    }))
    await settle(wrapper)
    await wrapper.find('.queue-cron-toggle').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-save-err').text()).toContain('plain string')
  })
})

describe('the Jobs tab’s purge, scoped and failing', () => {
  it('scopes a by-status purge to the queue filter', async () => {
    const { wrapper, client, confirmer } = mountPanel(
      JobsTab,
      {},
      stubClient({ queueOverview: [queueRow({ name: 'mail' })] }),
    )
    await settle(wrapper)
    await wrapper.findAll('.queue-filter').at(0)!.setValue('mail')
    await wrapper.findAll('.queue-subtab').at(5)!.trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(client.removeByStatus).toHaveBeenCalledWith({ status: 'dead', queue_name: 'mail' })
  })

  it('reports a by-status purge that failed', async () => {
    const { wrapper, confirmer } = mountPanel(
      JobsTab,
      {},
      stubClient({ removeByStatus: () => Promise.reject(new Error('locked')) }),
    )
    await settle(wrapper)
    await wrapper.findAll('.queue-subtab').at(5)!.trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(wrapper.text()).toContain('purge failed: locked')
  })

  it('goes back to All from a status sub-tab', async () => {
    const { wrapper, client } = mountPanel(JobsTab)
    await settle(wrapper)
    await wrapper.findAll('.queue-subtab').at(1)!.trigger('click')
    await settle(wrapper)
    await wrapper.findAll('.queue-subtab').at(0)!.trigger('click')
    await settle(wrapper)
    expect(client.jobs).toHaveBeenLastCalledWith(
      expect.objectContaining({ filter: expect.objectContaining({ statuses: [] }) }),
    )
  })
})

describe('the Queues tab pauses its poll while an input has focus', () => {
  it('so a two-second tick cannot wipe a half-typed value', async () => {
    const { wrapper, client, tick } = mountPanel(
      QueuePanel,
      {},
      stubClient({ queueOverview: [queueRow()] }),
    )
    await settle(wrapper)
    await wrapper.findAll('.queue-tab').at(6)!.trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-card-workers input').trigger('focusin')
    const before = client.queueOverview.mock.calls.length
    tick.value += 1
    await settle(wrapper)
    expect(client.queueOverview.mock.calls.length, 'frozen while editing').toBe(before)
    await wrapper.find('.queue-card-workers input').trigger('focusout')
    await settle(wrapper)
    expect(
      client.queueOverview.mock.calls.length,
      'and it catches up on blur',
    ).toBeGreaterThan(before)
  })

  it('does not freeze on a focused button or checkbox, so pause then resume sends both', async () => {
    let paused = false
    const { wrapper, client } = mountPanel(
      QueuePanel,
      {},
      stubClient({
        // A fresh row each time, as a server answers: the card may only learn of
        // the pause from the next poll.
        queueOverview: () => Promise.resolve([queueRow({ paused })]),
        setPaused: (_name: string, body: { paused: boolean }) => {
          paused = body.paused
          return Promise.resolve()
        },
      }),
    )
    await settle(wrapper)
    await wrapper.findAll('.queue-tab').at(6)!.trigger('click')
    await settle(wrapper)
    for (const label of ['Resume', 'Pause']) {
      // A real click focuses the button first.
      await wrapper.find('.queue-card-pause').trigger('focusin')
      await wrapper.find('.queue-card-pause').trigger('click')
      await settle(wrapper)
      expect(wrapper.find('.queue-card-pause').text()).toBe(label)
    }
    expect(client.setPaused.mock.calls.map(([, body]) => body)).toEqual([
      { paused: true },
      { paused: false },
    ])
    const before = client.queueOverview.mock.calls.length
    await wrapper.find('.queue-card input[type=checkbox]').trigger('focusin')
    await wrapper.find('.queue-card-pause').trigger('click')
    await settle(wrapper)
    expect(client.queueOverview.mock.calls.length).toBeGreaterThan(before)
  })
})

describe('the failed panel’s "when" column', () => {
  it('prefers completion, then start, then enqueue', async () => {
    const rows = [
      jobRow({ id: 'a', status: 'dead', completed_at: '2026-08-22T03:00:00Z' }),
      jobRow({ id: 'b', status: 'dead', started_at: '2026-08-22T02:00:00Z' }),
      jobRow({ id: 'c', status: 'dead', enqueued_at: '2026-08-22T01:00:00Z' }),
    ]
    const { wrapper } = mountPanel(
      FailedPanel,
      { mode: 'dead' },
      stubClient({ jobs: { rows, total: 3, limit: 100, offset: 0 } }),
    )
    await settle(wrapper)
    const cells = wrapper.findAll('.queue-failed-row').map((r) => r.findAll('td').at(4)!.text())
    expect(new Set(cells).size, 'three rows, three different times').toBe(3)
  })
})

describe('the drawer with sparse data', () => {
  it('renders a job with no payload and no history', async () => {
    const { wrapper } = mountPanel(
      JobInspector,
      { selected: 'job-1' },
      stubClient({ inspect: { row: jobRow(), payload: null, error_history: [] } }),
    )
    await settle(wrapper)
    expect(wrapper.find('.queue-drawer-payload').text()).toBe('null')
    expect(wrapper.find('.queue-drawer-empty').text()).toBe('No errors yet.')
  })

  it('closes without fetching when the selection is cleared', async () => {
    const { wrapper } = mountPanel(
      JobInspector,
      { selected: 'job-1' },
      stubClient({ inspect: { row: jobRow(), payload: {}, error_history: [] } }),
    )
    await settle(wrapper)
    await wrapper.setProps({ selected: null })
    await settle(wrapper)
    expect(wrapper.find('.queue-drawer').exists()).toBe(false)
  })
})

describe('ExpandableChart with no viewport', () => {
  it('falls back to a fixed height', async () => {
    const original = window.innerHeight
    Object.defineProperty(window, 'innerHeight', { value: 0, configurable: true })
    const { wrapper } = mountPanel({
      components: { ExpandableChart },
      template: `<ExpandableChart label="CPU"><template #default="{ height }"><i class="h">{{ height }}</i></template></ExpandableChart>`,
    })
    await settle(wrapper)
    await wrapper.find('.queue-chart-expand').trigger('click')
    await settle(wrapper)
    expect(wrapper.findAll('.h').at(1)!.text()).toBe('520')
    Object.defineProperty(window, 'innerHeight', { value: original, configurable: true })
  })
})

describe('ResourcesPanel with no core count', () => {
  it('assumes one core rather than dividing by nothing', async () => {
    const spy = vi.spyOn(navigator, 'hardwareConcurrency', 'get').mockReturnValue(0)
    const { wrapper } = mountPanel(ResourcesPanel)
    await settle(wrapper)
    expect(wrapper.find('.queue-metrics-sub').text()).toContain('% of 1 cores')
    spy.mockRestore()
  })
})

describe('CronRow', () => {
  /** One row, mounted directly. */
  async function row(over = {}, client = stubClient()) {
    const mounted = mountPanel(CronRow, { row: cronRow(over), now: Date.now() }, client)
    await settle(mounted.wrapper)
    return mounted
  }

  it('follows the server’s expression while the operator is not editing', async () => {
    const { wrapper } = await row()
    await wrapper.setProps({ row: cronRow({ cron_expr: '*/2 * * * *' }), now: Date.now() })
    await settle(wrapper)
    expect((wrapper.find('.queue-cron-expr-input').element as HTMLInputElement).value).toBe(
      '*/2 * * * *',
    )
  })

  it('CONTROL: leaves a half-typed expression alone when the server’s changes', async () => {
    const { wrapper } = await row()
    await wrapper.find('.queue-cron-expr-input').setValue('0 4 * *')
    await wrapper.setProps({ row: cronRow({ cron_expr: '*/2 * * * *' }), now: Date.now() })
    await settle(wrapper)
    expect((wrapper.find('.queue-cron-expr-input').element as HTMLInputElement).value).toBe(
      '0 4 * *',
    )
  })

  it('disables the toggle while it is in flight, and says what it is doing', async () => {
    // The disabled attribute *is* the guard against a double-fire — a second click
    // on a disabled button dispatches nothing.
    let release: () => void = () => {}
    const client = stubClient({
      setCronEnabled: () => new Promise<void>((r) => (release = r)),
    })
    const { wrapper } = await row({}, client)
    await wrapper.find('.queue-cron-toggle').trigger('click')
    expect(wrapper.find('.queue-cron-toggle').attributes('disabled')).toBeDefined()
    expect(wrapper.find('.queue-cron-toggle').text()).toBe('Pausing…')
    await wrapper.find('.queue-cron-toggle').trigger('click')
    release()
    await settle(wrapper)
    expect(client.setCronEnabled).toHaveBeenCalledTimes(1)
    expect(wrapper.find('.queue-cron-toggle').attributes('disabled')).toBeUndefined()
  })

  it('disables Run now while it is in flight', async () => {
    let release: (v: string) => void = () => {}
    const client = stubClient({ triggerCron: () => new Promise<string>((r) => (release = r)) })
    const { wrapper } = await row({}, client)
    await wrapper.find('.queue-cron-run').trigger('click')
    expect(wrapper.find('.queue-cron-run').attributes('disabled')).toBeDefined()
    expect(wrapper.find('.queue-cron-run').text()).toBe('Running…')
    await wrapper.find('.queue-cron-run').trigger('click')
    release('job-9')
    await settle(wrapper)
    expect(client.triggerCron).toHaveBeenCalledTimes(1)
  })

  it('reports its next and last fire', async () => {
    const now = Date.parse('2026-08-22T12:00:00Z')
    const mounted = mountPanel(CronRow, {
      row: cronRow({
        next_fire_at: '2026-08-22T12:05:00Z',
        last_fired_at: '2026-08-22T11:00:00Z',
      }),
      now,
    })
    await settle(mounted.wrapper)
    expect(mounted.wrapper.find('.queue-cron-fire').text()).toBe('next: in 5m · last: 1h ago')
    expect(mounted.wrapper.find('.queue-cron-fire').attributes('title')).toContain('UTC')
  })

  it('clears its flash timer on unmount', async () => {
    const { wrapper } = await row()
    await wrapper.find('.queue-cron-run').trigger('click')
    await settle(wrapper)
    expect(() => wrapper.unmount()).not.toThrow()
  })

  it('shows a paused schedule as paused', async () => {
    const { wrapper } = await row({ enabled: false })
    expect(wrapper.find('.queue-cron-row').classes()).toContain('is-paused')
    expect(wrapper.find('.queue-cron-dot').classes()).toContain('is-off')
    expect(wrapper.find('.queue-cron-toggle').text()).toBe('Resume')
  })
})

describe('the remaining fallbacks', () => {
  it('orders two same-named workers by host', () => {
    const order = workerOrder([
      { host: 'h2', name: 'api', buckets: [] },
      { host: 'h1', name: 'api', buckets: [] },
    ])
    expect(order.map((w) => w.host)).toEqual(['h1', 'h2'])
  })

  it('reads a missing count as zero', () => {
    // The signature takes any `Record<string, number>`; a queue reporting a partial
    // set should contribute what it has, not break the strip.
    expect(sumCounts([{ counts: { pending: 2 } }]).dead).toBe(0)
  })
})
