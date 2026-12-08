/**
 * What a server lets the panel do and show, and what a queue's policy changes.
 *
 * The case these exist for is a `forge-relay` management mount: read-only,
 * payloads hidden, every queue deleting on delivery and never dead. A panel that
 * offered Delete there would offer what the server does not mount; one that
 * showed "37/5" would read a healthy retry streak as a bug.
 */
import { describe, expect, it } from 'vitest'

import { FULL_ACCESS, QueueError, createQueueClient } from '../src'
import type { QueueTransport } from '../src'
import {
  attemptsLabel,
  doneNeverKept,
  payloadHidden,
  policyBadges,
  policyOf,
  searchHidden,
} from '../src/panel/access'
import CronRow from '../src/panel/CronRow.vue'
import FailedPanel from '../src/panel/FailedPanel.vue'
import JobInspector from '../src/panel/JobInspector.vue'
import JobsTab from '../src/panel/JobsTab.vue'
import { affectedQueues, failedBulkPrompt } from '../src/panel/jobs'
import QueueCard from '../src/panel/QueueCard.vue'
import QueuePanel from '../src/panel/QueuePanel.vue'
import RegionSwitcher from '../src/panel/RegionSwitcher.vue'
import ScheduledTab from '../src/panel/ScheduledTab.vue'
import {
  FULL,
  RELAY,
  cronRow,
  jobRow,
  mountPanel,
  processRow,
  queueRow,
  settle,
  stubClient,
} from './harness'

const RELAY_POLICY = { delete_on_success: true, never_dead: true }
const relayQueue = (over = {}) => queueRow({ name: 'orders', policy: RELAY_POLICY, ...over })

/** A transport whose GET fails with `status`. */
function failing(status: number): QueueTransport {
  return {
    get: () => Promise.reject(new QueueError(status, 'GET', '/capabilities')),
    post: () => Promise.reject(new Error('unused')),
  }
}

describe('capabilities()', () => {
  it('reads the route', async () => {
    const transport: QueueTransport = {
      get: <T,>(path: string) => Promise.resolve({ path, ...RELAY } as T),
      post: () => Promise.reject(new Error('unused')),
    }
    expect(await createQueueClient(transport).capabilities()).toMatchObject({
      path: '/capabilities',
      read_only: true,
    })
  })

  it('treats a 404 from an older server as full access', async () => {
    expect(await createQueueClient(failing(404)).capabilities()).toEqual(FULL_ACCESS)
  })

  it('does not hide any other failure', async () => {
    await expect(createQueueClient(failing(401)).capabilities()).rejects.toThrow('401')
  })
})

describe('the access helpers', () => {
  it('know which payloads are hidden', () => {
    expect(payloadHidden(null, 'a')).toBe(true)
    expect(payloadHidden(FULL, 'a')).toBe(false)
    expect(payloadHidden(RELAY, 'a')).toBe(true)
    const partial = { ...FULL, payloads: 'partial' as const, payload_hidden_queues: ['a'] }
    expect(payloadHidden(partial, 'a')).toBe(true)
    expect(payloadHidden(partial, 'b')).toBe(false)
  })

  it('offer a payload search only where the server allows one', () => {
    expect(searchHidden(null, '')).toBe(true)
    expect(searchHidden(RELAY, 'b')).toBe(true)
    expect(searchHidden(FULL, '')).toBe(false)
    const partial = { ...FULL, payloads: 'partial' as const, payload_hidden_queues: ['a'] }
    expect(searchHidden(partial, '')).toBe(true)
    expect(searchHidden(partial, 'a')).toBe(true)
    expect(searchHidden(partial, 'b')).toBe(false)
    expect(searchHidden({ ...partial, payload_hidden_queues: [] }, '')).toBe(false)
  })

  it('label attempts and badges by policy', () => {
    const row = { attempts: 37, max_attempts: 5 }
    expect(attemptsLabel(row, RELAY_POLICY)).toBe('37')
    expect(attemptsLabel(row, { delete_on_success: false, never_dead: false })).toBe('37/5')
    expect(policyBadges(RELAY_POLICY)).toEqual(['deletes on delivery', 'never dead'])
    expect(policyBadges({ delete_on_success: false, never_dead: false })).toEqual([])
    expect(policyOf([], 'x')).toEqual({ delete_on_success: false, never_dead: false })
  })

  it('know where a done row can never exist', () => {
    expect(doneNeverKept([relayQueue()], 'orders')).toBe(true)
    expect(doneNeverKept([relayQueue()], '')).toBe(true)
    expect(doneNeverKept([relayQueue(), queueRow()], '')).toBe(false)
    expect(doneNeverKept([relayQueue(), queueRow()], 'default')).toBe(false)
    expect(doneNeverKept([], ''), 'no queues known: offer the tab').toBe(false)
    // An older server sends no policy: the default one, which keeps done rows.
    const old = { ...queueRow() } as Partial<ReturnType<typeof queueRow>>
    delete old.policy
    expect(doneNeverKept([old as ReturnType<typeof queueRow>], '')).toBe(false)
  })

  it('name the queues a status-wide action reaches', () => {
    const queues = [
      queueRow({ name: 'alpha', counts: { ...queueRow().counts, failed: 3 } }),
      queueRow({ name: 'beta', counts: { ...queueRow().counts, failed: 1 } }),
      queueRow({ name: 'idle' }),
    ]
    expect(affectedQueues(queues, 'failed')).toBe('alpha (3), beta (1)')
    expect(affectedQueues(queues, 'dead')).toBe('every queue')
    expect(affectedQueues(queues, 'not-a-status')).toBe('every queue')
    expect(failedBulkPrompt('retry', 'failed', '', 'alpha (3)')).toBe(
      'Retry every `failed` job in: alpha (3)?',
    )
    expect(failedBulkPrompt('purge', 'dead', 'beta', '')).toContain('in `beta`')
  })
})

describe('a read-only server', () => {
  it('gets no mutating control anywhere in the panel', async () => {
    const client = stubClient({
      capabilities: RELAY,
      queueOverview: [relayQueue({ counts: { ...queueRow().counts, failed: 2 } })],
      jobs: { rows: [jobRow({ queue_name: 'orders', status: 'failed' })], total: 1, limit: 50, offset: 0 },
      scheduled: [jobRow({ queue_name: 'orders' })],
      cron: [cronRow()],
    })
    const { wrapper } = mountPanel(QueuePanel, {}, client)
    await settle(wrapper)
    expect(wrapper.findAll('.queue-panel-mode').map((m) => m.text())).toEqual([
      'read-only',
      'payloads hidden',
    ])
    expect(wrapper.find('.queue-demo-btn').exists()).toBe(false)
    const forbidden = [
      '.queue-jobs-purge',
      '.queue-jobs-bulk',
      '.queue-bulk-btn',
      '.queue-failed-retry-all',
      '.queue-failed-retry',
      '.queue-card-pause',
      '.queue-card-cleanup',
      '.queue-card-workers input',
      '.queue-card-retain input',
      '.queue-scheduled-run-now',
      '.queue-cron-toggle',
      '.queue-cron-run',
      '.queue-cron-save',
      '.queue-cron-dedupe input',
      '.queue-jobs-checkcol',
    ]
    for (let i = 0; i < 8; i += 1) {
      await wrapper.findAll('.queue-tab').at(i)!.trigger('click')
      await settle(wrapper)
      for (const selector of forbidden) {
        expect(wrapper.find(selector).exists(), `${selector} on tab ${i}`).toBe(false)
      }
    }
  })

  it('stays read-only until the capabilities answer, and says when they cannot', async () => {
    const { wrapper } = mountPanel(
      QueuePanel,
      {},
      stubClient({ capabilities: () => Promise.reject(new Error('refused')) }),
    )
    await settle(wrapper)
    expect(wrapper.find('.queue-demo-btn').exists()).toBe(false)
    expect(wrapper.text()).toContain("Could not load the server's capabilities: refused")
    const { wrapper: flat } = mountPanel(
      QueuePanel,
      {},
      stubClient({ capabilities: () => Promise.reject('flat') }),
    )
    await settle(flat)
    expect(flat.text()).toContain('capabilities: flat')
  })

  it('says read-only alone when payloads are still shown', async () => {
    const { wrapper } = mountPanel(
      QueuePanel,
      {},
      stubClient({ capabilities: { ...RELAY, payloads: 'full' } }),
    )
    await settle(wrapper)
    expect(wrapper.findAll('.queue-panel-mode').map((m) => m.text())).toEqual(['read-only'])
  })

  it('keeps every control on a full-access server', async () => {
    const { wrapper } = mountPanel(QueuePanel, {}, stubClient({ capabilities: FULL }))
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-modes').exists()).toBe(false)
    expect(wrapper.find('.queue-demo-btn').exists()).toBe(true)
  })

  it('shows a cron schedule as text', async () => {
    const { wrapper } = mountPanel(CronRow, { row: cronRow({ dedupe_key: 'x' }), now: 0 }, stubClient(), {
      capabilities: RELAY,
    })
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-expr code').text()).toBe('0 3 * * *')
    expect(wrapper.text()).toContain('skip if running: yes')
    const { wrapper: off } = mountPanel(CronRow, { row: cronRow(), now: 0 }, stubClient(), {
      capabilities: RELAY,
    })
    await settle(off)
    expect(off.text()).toContain('skip if running: no')
  })

  it('hides the Scheduled tab action column', async () => {
    const { wrapper } = mountPanel(ScheduledTab, {}, stubClient({ scheduled: [jobRow()] }), {
      capabilities: RELAY,
    })
    await settle(wrapper)
    expect(wrapper.find('.queue-scheduled-actions').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Actions')
  })
})

describe('hidden payloads', () => {
  async function inspector(capabilities: typeof FULL | null, over = {}) {
    const detail = {
      row: jobRow({ queue_name: 'orders' }),
      payload: { secret: 'x-signature' },
      error_history: [],
      payload_redacted: false,
      ...over,
    }
    const mounted = mountPanel(JobInspector, { selected: 'job-1' }, stubClient({ inspect: detail }), {
      capabilities,
    })
    await settle(mounted.wrapper)
    return mounted.wrapper
  }

  it('the drawer says the payload is hidden instead of showing it', async () => {
    const wrapper = await inspector(FULL, { payload: null, payload_redacted: true })
    expect(wrapper.find('.queue-drawer-payload-hidden').text()).toBe('Payload hidden by the server.')
    expect(wrapper.find('.queue-drawer-payload').exists()).toBe(false)
  })

  it('hides it on a hidden queue even if a payload came back', async () => {
    const wrapper = await inspector({ ...FULL, payloads: 'partial', payload_hidden_queues: ['orders'] })
    expect(wrapper.text()).not.toContain('x-signature')
    expect(wrapper.find('.queue-drawer-foot').exists()).toBe(true)
  })

  it('shows it where the server shows it', async () => {
    const wrapper = await inspector(FULL)
    expect(wrapper.find('.queue-drawer-payload').text()).toContain('x-signature')
  })

  it('hides the drawer actions on a read-only server', async () => {
    const wrapper = await inspector(RELAY)
    expect(wrapper.find('.queue-drawer-foot').exists()).toBe(false)
  })

  it('offers no payload search, and drops one already typed', async () => {
    const partial = { ...FULL, payloads: 'partial' as const, payload_hidden_queues: ['orders'] }
    const { wrapper, client } = mountPanel(JobsTab, {}, stubClient({ queueOverview: [relayQueue(), queueRow()] }), {
      capabilities: partial,
    })
    await settle(wrapper)
    // Every queue includes a hidden one: no search.
    expect(wrapper.find('.queue-filter-search').exists()).toBe(false)
    await wrapper.findAll('.queue-filter').at(0)!.setValue('default')
    await settle(wrapper)
    await wrapper.find('.queue-filter-search').setValue('needle')
    await settle(wrapper)
    await wrapper.findAll('.queue-filter').at(0)!.setValue('orders')
    await settle(wrapper)
    expect(wrapper.find('.queue-filter-search').exists()).toBe(false)
    const last = client.jobs.mock.calls.at(-1)![0] as { filter: { payload_search: unknown } }
    expect(last.filter.payload_search).toBeNull()
  })
})

describe('queue policies', () => {
  it('a delete-on-success card counts its deliveries of the last hour instead of done', async () => {
    const { wrapper } = mountPanel(
      QueueCard,
      { queue: relayQueue({ delivered_last_hour: 1234 }) },
      stubClient(),
      { capabilities: RELAY },
    )
    await settle(wrapper)
    const chip = wrapper.findAll('.queue-chip').find((c) => c.text().includes('delivered'))!
    expect(chip.find('.queue-chip-n').text()).toBe('1234')
    expect(chip.find('.queue-chip-label').text()).toBe('delivered (last hour)')
    expect(chip.classes()).toContain('is-done')
    // An older server sends no count: no chip rather than a made-up zero.
    const old = mountPanel(QueueCard, { queue: relayQueue() }, stubClient(), { capabilities: RELAY })
    await settle(old.wrapper)
    expect(old.wrapper.text()).not.toContain('delivered')
    // A default queue keeps its done chip and never shows the delivered one.
    const plain = mountPanel(QueueCard, { queue: queueRow({ delivered_last_hour: 7 }) }, stubClient())
    await settle(plain.wrapper)
    const labels = plain.wrapper.findAll('.queue-chip-label').map((l) => l.text())
    expect(labels).toContain('done')
    expect(labels).not.toContain('delivered (last hour)')
  })

  it('the Jobs tab offers no Done tab where no done row can exist', async () => {
    const tabs = (w: { findAll: (s: string) => { text: () => string }[] }) =>
      w.findAll('.queue-subtab').map((t) => t.text())
    // Every queue deletes on success: no Done, even for All queues.
    const only = mountPanel(JobsTab, {}, stubClient({ queueOverview: [relayQueue()] }), {
      capabilities: RELAY,
      queues: [relayQueue()],
    })
    await settle(only.wrapper)
    expect(tabs(only.wrapper)).not.toContain('Done')
    expect(tabs(only.wrapper)).toContain('Pending')
    // Mixed: All queues and the default queue offer it; the relay queue does not.
    const mixed = mountPanel(
      JobsTab,
      {},
      stubClient({ queueOverview: [relayQueue(), queueRow()] }),
      { capabilities: FULL, queues: [relayQueue(), queueRow()] },
    )
    await settle(mixed.wrapper)
    expect(tabs(mixed.wrapper)).toContain('Done')
    await mixed.wrapper.findAll('.queue-subtab').find((t) => t.text() === 'Done')!.trigger('click')
    await settle(mixed.wrapper)
    await mixed.wrapper.findAll('.queue-filter').at(0)!.setValue('orders')
    await settle(mixed.wrapper)
    expect(tabs(mixed.wrapper)).not.toContain('Done')
    // The Done filter it was on falls back to All.
    const last = mixed.client.jobs.mock.calls.at(-1)![0] as { filter: { statuses: string[] } }
    expect(last.filter.statuses).toEqual([])
    await mixed.wrapper.findAll('.queue-filter').at(0)!.setValue('default')
    await settle(mixed.wrapper)
    expect(tabs(mixed.wrapper)).toContain('Done')
  })

  it('badge the card and relabel what the policy changes', async () => {
    const queue = relayQueue({
      counts: { pending: 4, scheduled: 0, in_progress: 37, done: 0, failed: 2, dead: 0 },
      processes: [processRow({ current_job_id: 'job-1' })],
    })
    const { wrapper } = mountPanel(QueueCard, { queue }, stubClient(), { capabilities: RELAY })
    await settle(wrapper)
    expect(wrapper.findAll('.queue-policy-badge').map((b) => b.text())).toEqual([
      'deletes on delivery',
      'never dead',
    ])
    const labels = wrapper.findAll('.queue-chip-label').map((l) => l.text())
    expect(labels).not.toContain('done')
    expect(labels).toContain('awaiting retry')
    // One batched process holding 37 jobs: the count, not the heartbeat.
    expect(wrapper.find('.queue-card-meta').text()).toContain('in-flight 37')
    // Never dead: no retention applies, so none is shown.
    expect(wrapper.text()).not.toContain('retain')
    expect(wrapper.find('.queue-card-workers').text()).toBe('Slots 4')
    expect(wrapper.find('.queue-card-owned').text()).toBe('set by forge-relay at start')
    expect(wrapper.text()).toContain('backoff 60s → 3600s')
  })

  it('a config owner makes workers and backoff read-only but leaves pause', async () => {
    const owned = { ...FULL, config_owner: 'forge-relay' }
    const { wrapper } = mountPanel(
      QueueCard,
      { queue: queueRow({ backoff_enabled: false }) },
      stubClient(),
      { capabilities: owned },
    )
    await settle(wrapper)
    expect(wrapper.find('.queue-card-workers input').exists()).toBe(false)
    expect(wrapper.find('.queue-card-backoff-toggle').exists()).toBe(false)
    expect(wrapper.text()).toContain('backoff off')
    expect(wrapper.find('.queue-card-pause').exists()).toBe(true)
    expect(wrapper.findAll('.queue-card-retain input')).toHaveLength(2)
    expect(wrapper.find('.queue-card-cleanup').exists()).toBe(true)
  })

  it('offers nothing while the capabilities are unknown', async () => {
    const { wrapper } = mountPanel(QueueCard, { queue: queueRow() }, stubClient(), { capabilities: null })
    await settle(wrapper)
    expect(wrapper.find('.queue-card-pause').exists()).toBe(false)
  })

  it('a read-only default queue shows its retention as text', async () => {
    const { wrapper } = mountPanel(QueueCard, { queue: queueRow() }, stubClient(), { capabilities: RELAY })
    await settle(wrapper)
    expect(wrapper.text()).toContain('retain done 7d')
    expect(wrapper.text()).toContain('retain dead 30d')
  })

  it('an older server without a policy is a default queue', async () => {
    const queue = queueRow()
    delete (queue as Partial<typeof queue>).policy
    const { wrapper } = mountPanel(QueueCard, { queue }, stubClient())
    await settle(wrapper)
    expect(wrapper.find('.queue-policy-badge').exists()).toBe(false)
    expect(wrapper.findAll('.queue-chip')).toHaveLength(6)
  })

  it('show never-dead attempts as a count in every table', async () => {
    const row = jobRow({ queue_name: 'orders', status: 'failed', attempts: 37, max_attempts: 5 })
    const state = { capabilities: FULL, queues: [relayQueue()] }
    const page = { rows: [row], total: 1, limit: 50, offset: 0 }
    const failedTab = mountPanel(FailedPanel, { mode: 'retries' }, stubClient({ jobs: page }), state)
    await settle(failedTab.wrapper)
    expect(failedTab.wrapper.find('.queue-failed-attempts').text()).toBe('37')
    const jobs = mountPanel(JobsTab, {}, stubClient({ jobs: page }), state)
    await settle(jobs.wrapper)
    expect(jobs.wrapper.find('.queue-jobs-row').text()).toContain('37')
    expect(jobs.wrapper.find('.queue-jobs-row').text()).not.toContain('37/5')
    const drawer = mountPanel(
      JobInspector,
      { selected: 'job-1' },
      stubClient({ inspect: { row, payload: {}, error_history: [], payload_redacted: false } }),
      state,
    )
    await settle(drawer.wrapper)
    expect(drawer.wrapper.find('.queue-drawer-meta').text()).toContain('Attempts37Priority')
  })
})

describe('scoped Retries / Dead actions', () => {
  const queues = [
    queueRow({ name: 'alpha', counts: { ...queueRow().counts, failed: 3 } }),
    queueRow({ name: 'beta', counts: { ...queueRow().counts, failed: 1 } }),
  ]
  const page = { rows: [jobRow({ status: 'failed' })], total: 1, limit: 100, offset: 0 }

  async function scoped() {
    const mounted = mountPanel(FailedPanel, { mode: 'retries' }, stubClient({ jobs: page }), {
      capabilities: FULL,
      queues,
    })
    await settle(mounted.wrapper)
    return mounted
  }

  it('lists the queues before acting on all of them', async () => {
    const { wrapper, client, confirmer } = await scoped()
    expect(wrapper.findAll('.queue-failed-scope option').map((o) => o.text())).toEqual([
      'All queues',
      'alpha',
      'beta',
    ])
    await wrapper.find('.queue-failed-retry-all').trigger('click')
    expect(confirmer.pending.value!.message).toBe('Retry every `failed` job in: alpha (3), beta (1)?')
    expect(client.retryAllByStatus).not.toHaveBeenCalled()
    await wrapper.find('.queue-jobs-purge').trigger('click')
    expect(confirmer.pending.value!.message).toContain('Delete every `failed` job in: alpha (3), beta (1)?')
  })

  it('scopes the list, the retry and the purge to the chosen queue', async () => {
    const { wrapper, client, confirmer } = await scoped()
    await wrapper.find('.queue-failed-scope').setValue('beta')
    await settle(wrapper)
    const last = client.jobs.mock.calls.at(-1)![0] as { filter: { queues: string[] } }
    expect(last.filter.queues).toEqual(['beta'])
    await wrapper.find('.queue-failed-retry-all').trigger('click')
    await settle(wrapper)
    expect(client.retryAllByStatus).toHaveBeenCalledWith({ status: 'failed', queue_name: 'beta' })
    await wrapper.find('.queue-jobs-purge').trigger('click')
    expect(confirmer.pending.value!.message).toContain('in `beta`')
    confirmer.pending.value!.onConfirm()
    await settle(wrapper)
    expect(client.removeByStatus).toHaveBeenCalledWith({ status: 'failed', queue_name: 'beta' })
  })
})

describe('RegionSwitcher', () => {
  it('remounts the panel against the region picked', async () => {
    const east = stubClient({ queueOverview: [queueRow({ name: 'east-q' })] })
    const west = stubClient({ capabilities: RELAY, queueOverview: [relayQueue()] })
    const regions = [
      { id: 'east', label: 'East', client: east },
      { id: 'west', label: 'West', client: west },
    ]
    const { wrapper } = mountPanel(RegionSwitcher, { regions })
    await settle(wrapper)
    const tabs = wrapper.findAll('.queue-region-tab')
    expect(tabs.map((t) => t.text())).toEqual(['East', 'West'])
    expect(tabs[0]!.classes()).toContain('is-active')
    expect(tabs[0]!.attributes('aria-pressed')).toBe('true')
    expect(east.queueOverview).toHaveBeenCalled()
    expect(west.queueOverview).not.toHaveBeenCalled()

    await tabs[1]!.trigger('click')
    await settle(wrapper)
    expect(wrapper.findAll('.queue-region-tab')[1]!.classes()).toContain('is-active')
    expect(west.queueOverview).toHaveBeenCalled()
    expect(west.capabilities).toHaveBeenCalled()
    expect(wrapper.find('.queue-panel-mode').text()).toBe('read-only')
    expect(wrapper.findComponent(RegionSwitcher).emitted('update:modelValue')).toEqual([['west']])
    // The East panel is gone: its client is not called again.
    const eastCalls = east.queueOverview.mock.calls.length
    await wrapper.findAll('.queue-tab').at(6)!.trigger('click')
    await settle(wrapper)
    expect(east.queueOverview.mock.calls.length).toBe(eastCalls)
    expect(wrapper.text()).toContain('orders')
  })

  it('follows a bound region, and falls back to the first for an unknown one', async () => {
    const a = stubClient()
    const b = stubClient()
    const regions = [
      { id: 'a', label: 'A', client: a },
      { id: 'b', label: 'B', client: b },
    ]
    const { wrapper } = mountPanel(RegionSwitcher, { regions, modelValue: 'b' })
    await settle(wrapper)
    expect(b.queueOverview).toHaveBeenCalled()
    expect(a.queueOverview).not.toHaveBeenCalled()
    const { wrapper: unknown } = mountPanel(RegionSwitcher, { regions, modelValue: 'zz' })
    await settle(unknown)
    expect(unknown.findAll('.queue-region-tab')[0]!.classes()).toContain('is-active')
    const { wrapper: none } = mountPanel(RegionSwitcher, { regions: [] })
    await settle(none)
    expect(none.find('.queue-panel').exists()).toBe(false)
  })
})
