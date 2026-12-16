/**
 * The root panel, the queue cards, the drawer and the modal.
 */
import { describe, expect, it, vi } from 'vitest'

import ConfirmModal from '../src/panel/ConfirmModal.vue'
import JobInspector from '../src/panel/JobInspector.vue'
import QueueCard from '../src/panel/QueueCard.vue'
import QueuePanel from '../src/panel/QueuePanel.vue'
import { jobRow, mountPanel, processRow, queueRow, settle, stubClient } from './harness'

async function panel(over = {}, props = {}) {
  const mounted = mountPanel(QueuePanel, props, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

describe('QueuePanel', () => {
  it('offers all eight tabs, starting on Overview', async () => {
    const { wrapper } = await panel()
    const tabs = wrapper.findAll('.queue-tab').map((t) => t.text())
    expect(tabs).toEqual([
      'Overview',
      'Jobs',
      'Scheduled',
      'Retries',
      'Dead',
      'Cron',
      'Queues',
      'Workers',
    ])
    expect(wrapper.findAll('.queue-tab').at(0)!.classes()).toContain('active')
  })

  it('switches tab on click', async () => {
    const { wrapper } = await panel()
    await wrapper.findAll('.queue-tab').at(1)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-jobs').exists()).toBe(true)
  })

  it('reaches every tab without throwing', async () => {
    const { wrapper } = await panel({
      queueOverview: [queueRow()],
    })
    for (let i = 0; i < 8; i += 1) {
      await wrapper.findAll('.queue-tab').at(i)!.trigger('click')
      await settle(wrapper)
      expect(wrapper.find('.queue-tab-body').exists()).toBe(true)
    }
  })

  it('enqueues the demo job and refreshes', async () => {
    const { wrapper, client } = await panel()
    await wrapper.find('.queue-demo-btn').trigger('click')
    await settle(wrapper)
    expect(client.enqueueDemo).toHaveBeenCalledWith({ payload: {} })
    expect(client.queueOverview.mock.calls.length).toBeGreaterThan(1)
  })

  it('reports a demo enqueue that failed', async () => {
    const { wrapper } = await panel({ enqueueDemo: () => Promise.reject(new Error('no route')) })
    await wrapper.find('.queue-demo-btn').trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('Enqueue demo failed: no route')
  })

  it('surfaces an overview load failure', async () => {
    const { wrapper } = await panel({ queueOverview: () => Promise.reject(new Error('down')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('down')
  })

  it('changing the cadence changes what the tabs poll on', async () => {
    const { wrapper } = await panel()
    await wrapper.find('.queue-poll-select').setValue('5000')
    await settle(wrapper)
    expect((wrapper.find('.queue-poll-select').element as HTMLSelectElement).value).toBe('5000')
  })

  it('says so when no queue is registered', async () => {
    const { wrapper } = await panel()
    await wrapper.findAll('.queue-tab').at(6)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-empty').text()).toContain('No queues registered yet')
  })

  it('opens the drawer on a row, and closes it again', async () => {
    const { wrapper } = await panel({
      jobs: { rows: [jobRow()], total: 1, limit: 50, offset: 0 },
      inspect: { row: jobRow(), payload: {}, error_history: [] },
    })
    await wrapper.findAll('.queue-tab').at(1)!.trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-jobs-row').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-drawer').exists()).toBe(true)
    await wrapper.find('.queue-drawer-close').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-drawer').exists()).toBe(false)
  })

  it('starts on the tab the host bound, not on Overview', async () => {
    const { wrapper } = await panel({}, { tab: 'Cron' })
    expect(wrapper.find('.queue-cron').exists()).toBe(true)
  })

  it('tells the host which tab the reader moved to', async () => {
    const { wrapper } = await panel({}, { tab: 'Overview' })
    await wrapper.findAll('.queue-tab').at(1)!.trigger('click')
    expect(wrapper.findComponent(QueuePanel).emitted('update:tab')).toEqual([['Jobs']])
  })

  it('falls back rather than rendering nothing when the bound name is not a tab', async () => {
    // The value came from a URL. A stale bookmark should land somewhere, not nowhere.
    const { wrapper } = await panel({}, { tab: 'Sprockets' })
    expect(wrapper.findAll('.queue-tab').at(0)!.classes()).toContain('active')
  })

  it('opens the drawer from a host-supplied id, without touching a tab', async () => {
    const { wrapper } = await panel(
      { inspect: { row: jobRow(), payload: {}, error_history: [] } },
      { selected: 'job-1' },
    )
    expect(wrapper.find('.queue-drawer-id').text()).toBe('job-1')
  })
})

describe('QueueCard', () => {
  async function card(over: Parameters<typeof queueRow>[0] = {}, client = stubClient()) {
    const mounted = mountPanel(QueueCard, { queue: queueRow(over) }, client)
    await settle(mounted.wrapper)
    return mounted
  }

  it('reports its worker and in-flight counts', async () => {
    const { wrapper } = await card({
      processes: [processRow(), processRow({ process_id: 'p2', current_job_id: 'j9' })],
    })
    expect(wrapper.find('.queue-card-meta').text()).toBe('processes 2 · slots 4 · in-flight 1')
  })

  it('shows the dot state', async () => {
    expect((await card({ paused: true })).wrapper.find('.queue-card-dot').classes()).toContain(
      'is-paused',
    )
    expect((await card()).wrapper.find('.queue-card-dot').classes()).toContain('is-down')
    expect(
      (await card({ processes: [processRow()] })).wrapper.find('.queue-card-dot').classes(),
    ).toContain('is-live')
  })

  it('pauses and resumes', async () => {
    const { wrapper, client } = await card()
    expect(wrapper.find('.queue-card-pause').text()).toBe('Pause')
    await wrapper.find('.queue-card-pause').trigger('click')
    await settle(wrapper)
    expect(client.setPaused).toHaveBeenCalledWith('default', { paused: true })
  })

  it('clamps the worker count instead of forwarding whatever was typed', async () => {
    const { wrapper, client } = await card()
    await wrapper.find('.queue-card-workers input').setValue('9999')
    await settle(wrapper)
    expect(client.setMaxWorkers).toHaveBeenCalledWith('default', { n: 64 })
  })

  it('ignores a worker count that is not a number', async () => {
    const { wrapper, client } = await card()
    await wrapper.find('.queue-card-workers input').setValue('')
    await settle(wrapper)
    expect(client.setMaxWorkers).not.toHaveBeenCalled()
  })

  // `card()` never re-renders with a new row, which is what a focused field does to
  // the panel's poll: each save must still carry the one before it.
  it('sends both retention fields, keeping an edit the row does not show yet', async () => {
    const { wrapper, client } = await card()
    await wrapper.findAll('.queue-card-retain input').at(0)!.setValue('14')
    await wrapper.findAll('.queue-card-retain input').at(1)!.setValue('90')
    await settle(wrapper)
    expect(client.setRetention.mock.calls).toEqual([
      ['default', { done_days: 14, dead_days: 30 }],
      ['default', { done_days: 14, dead_days: 90 }],
    ])
  })

  it('forgets an edit once a fresh row arrives, or when it was refused', async () => {
    const { wrapper, client } = await card()
    const [done, dead] = wrapper.findAll('.queue-card-retain input')
    await done!.setValue('14')
    await settle(wrapper)
    await wrapper.setProps({ queue: queueRow({ retain_done_days: 5 }) })
    await dead!.setValue('90')
    await settle(wrapper)
    expect(client.setRetention).toHaveBeenLastCalledWith('default', { done_days: 5, dead_days: 90 })
    client.setRetention.mockRejectedValueOnce(new Error('locked'))
    await done!.setValue('21')
    await settle(wrapper)
    await dead!.setValue('60')
    await settle(wrapper)
    expect(client.setRetention).toHaveBeenLastCalledWith('default', { done_days: 5, dead_days: 60 })
  })

  it('ignores a retention value that is not a number', async () => {
    const { wrapper, client } = await card()
    await wrapper.findAll('.queue-card-retain input').at(0)!.setValue('')
    await settle(wrapper)
    expect(client.setRetention).not.toHaveBeenCalled()
  })

  it('sends the whole backoff triple, keeping edits the row does not show yet', async () => {
    const { wrapper, client } = await card()
    await wrapper.findAll('.queue-card-retain input').at(2)!.setValue('30')
    await wrapper.findAll('.queue-card-retain input').at(3)!.setValue('7200')
    await wrapper.find('.queue-card-backoff-toggle input').setValue(false)
    await settle(wrapper)
    expect(client.setBackoff.mock.calls.map(([, body]) => body)).toEqual([
      { enabled: true, base_seconds: 30, max_seconds: 3600 },
      { enabled: true, base_seconds: 30, max_seconds: 7200 },
      { enabled: false, base_seconds: 30, max_seconds: 7200 },
    ])
  })

  it('ignores a backoff value that is not a number', async () => {
    const { wrapper, client } = await card()
    await wrapper.findAll('.queue-card-retain input').at(2)!.setValue('')
    await settle(wrapper)
    expect(client.setBackoff).not.toHaveBeenCalled()
  })

  it('runs a cleanup on demand', async () => {
    const { wrapper, client } = await card()
    await wrapper.find('.queue-card-cleanup').trigger('click')
    await settle(wrapper)
    expect(client.cleanup).toHaveBeenCalled()
  })

  it('reports a write that failed', async () => {
    const { wrapper } = await card({}, stubClient({ setPaused: () => Promise.reject(new Error('ro')) }))
    await wrapper.find('.queue-card-pause').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('Pause failed: ro')
  })

  it('counts down a throttle, and drops the badge once it elapses', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = await card({ throttled_until: new Date(Date.now() + 8000).toISOString() })
      const badge = () => wrapper.find('.queue-card-throttle')
      expect(badge().text()).toContain('resuming in 8s')
      vi.advanceTimersByTime(3000)
      await settle(wrapper)
      expect(badge().text()).toContain('resuming in 5s')
      vi.advanceTimersByTime(5000)
      await settle(wrapper)
      expect(badge().exists()).toBe(false)
    } finally {
      vi.useRealTimers()
    }
  })

  it('greys a zero count', async () => {
    const { wrapper } = await card({
      counts: { pending: 3, scheduled: 0, in_progress: 0, done: 0, failed: 0, dead: 0 },
    })
    const chips = wrapper.findAll('.queue-chip')
    expect(chips.at(0)!.classes()).not.toContain('is-zero')
    expect(chips.at(1)!.classes()).toContain('is-zero')
  })

  it('lists its processes with an idle marker and an uptime', async () => {
    const { wrapper } = await card({ processes: [processRow()] })
    expect(wrapper.find('.queue-proc-job').text()).toBe('idle')
    expect(wrapper.find('.queue-proc-uptime').text()).toMatch(/^up /)
  })
})

describe('ConfirmModal', () => {
  it('shows nothing until something asks', async () => {
    const { wrapper } = mountPanel(ConfirmModal)
    expect(wrapper.find('.queue-confirm').exists()).toBe(false)
  })

  it('runs the action only on the affirmative button', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    let ran = 0
    confirmer.ask('Sure?', 'Do it', () => (ran += 1))
    await settle(wrapper)
    await wrapper.find('.queue-confirm-cancel').trigger('click')
    expect(ran).toBe(0)
    confirmer.ask('Sure?', 'Do it', () => (ran += 1))
    await settle(wrapper)
    await wrapper.find('.queue-confirm-go').trigger('click')
    expect(ran).toBe(1)
  })

  it('dismisses on the scrim', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    confirmer.ask('Sure?', 'Do it', () => {})
    await settle(wrapper)
    await wrapper.find('.queue-confirm-scrim').trigger('click')
    expect(wrapper.find('.queue-confirm').exists()).toBe(false)
  })

  it('cannot be double-fired by a fast second click', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    let ran = 0
    confirmer.ask('Delete 900 jobs?', 'Delete', () => (ran += 1))
    await settle(wrapper)
    const button = wrapper.find('.queue-confirm-go')
    await button.trigger('click')
    await button.trigger('click')
    expect(ran).toBe(1)
  })
})

describe('JobInspector', () => {
  async function drawer(over = {}, selected: string | null = 'job-1') {
    const mounted = mountPanel(JobInspector, { selected }, stubClient(over))
    await settle(mounted.wrapper)
    return mounted
  }

  it('shows nothing when nothing is selected', async () => {
    const { wrapper } = await drawer({}, null)
    expect(wrapper.find('.queue-drawer').exists()).toBe(false)
  })

  it('renders the job, its payload and its history', async () => {
    const { wrapper } = await drawer({
      inspect: {
        row: jobRow({ last_error: 'boom', process_id: 'p1', dedupe_key: 'k' }),
        payload: { user: 9 },
        error_history: [{ attempt: 1, at: 'then', message: 'boom' }],
      },
    })
    expect(wrapper.find('.queue-drawer-id').text()).toBe('job-1')
    expect(wrapper.find('.queue-drawer-payload').text()).toContain('"user": 9')
    expect(wrapper.findAll('.queue-drawer-history-row')).toHaveLength(1)
  })

  it('says when a job has never failed', async () => {
    const { wrapper } = await drawer({
      inspect: { row: jobRow(), payload: {}, error_history: [] },
    })
    expect(wrapper.find('.queue-drawer-empty').text()).toBe('No errors yet.')
  })

  it('acts on the job and closes', async () => {
    const { wrapper, client } = await drawer({
      inspect: { row: jobRow(), payload: {}, error_history: [] },
    })
    await wrapper.findAll('.queue-bulk-btn').at(0)!.trigger('click')
    await settle(wrapper)
    expect(client.retry).toHaveBeenCalledWith({ ids: ['job-1'] })
    expect(wrapper.findComponent(JobInspector).emitted('close')).toBeTruthy()
  })

  it('routes each button to its own call', async () => {
    const inspect = { row: jobRow(), payload: {}, error_history: [] }
    const requeue = await drawer({ inspect })
    await requeue.wrapper.findAll('.queue-bulk-btn').at(1)!.trigger('click')
    await settle(requeue.wrapper)
    expect(requeue.client.requeue).toHaveBeenCalled()

    const remove = await drawer({ inspect })
    await remove.wrapper.findAll('.queue-bulk-btn').at(2)!.trigger('click')
    await settle(remove.wrapper)
    expect(remove.client.remove).toHaveBeenCalled()
  })

  it('stays open on a failed action, with the reason', async () => {
    const { wrapper } = await drawer({
      inspect: { row: jobRow(), payload: {}, error_history: [] },
      retry: () => Promise.reject(new Error('busy')),
    })
    await wrapper.findAll('.queue-bulk-btn').at(0)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toBe('busy')
    expect(wrapper.findComponent(JobInspector).emitted('close')).toBeUndefined()
  })

  it('reports a fetch that failed', async () => {
    const { wrapper } = await drawer({ inspect: () => Promise.reject(new Error('gone')) })
    expect(wrapper.find('.queue-panel-err').text()).toBe('gone')
    expect(wrapper.find('.queue-drawer-empty').text()).toBe('No detail.')
  })

  it('closes on the scrim', async () => {
    const { wrapper } = await drawer({
      inspect: { row: jobRow(), payload: {}, error_history: [] },
    })
    await wrapper.find('.queue-drawer-scrim').trigger('click')
    expect(wrapper.findComponent(JobInspector).emitted('close')).toBeTruthy()
  })
})
