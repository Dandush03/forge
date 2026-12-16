/**
 * The Retries and Dead tabs, and the Scheduled tab beside them.
 *
 * Every mutation here has a success and a failure path, and the failure path is the
 * one that matters: an operator who clicks "Retry all" and sees nothing cannot tell
 * a no-op from an outage.
 */
import { describe, expect, it } from 'vitest'

import FailedPanel from '../src/panel/FailedPanel.vue'
import ScheduledTab from '../src/panel/ScheduledTab.vue'
import { jobRow, mountPanel, settle, stubClient } from './harness'

async function failed(over = {}, mode = 'retries') {
  const mounted = mountPanel(FailedPanel, { mode }, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

/** One failed row, so the table and its buttons render. */
const ROW = { rows: [jobRow({ status: 'failed', attempts: 2, last_error: 'boom' })], total: 1, limit: 100, offset: 0 }

describe('FailedPanel', () => {
  it('names the two surfaces differently when empty', async () => {
    const { wrapper: retries } = await failed()
    expect(retries.find('.queue-empty').text()).toContain('currently retrying')
    const { wrapper: dead } = await failed({}, 'dead')
    expect(dead.find('.queue-empty').text()).toContain('exhausted its retries')
  })

  it('asks for its own status, not every job', async () => {
    const { client } = await failed({}, 'dead')
    expect(client.jobs).toHaveBeenCalledWith(
      expect.objectContaining({ filter: expect.objectContaining({ statuses: ['dead'] }) }),
    )
  })

  it('renders a row with its attempts and its truncated error', async () => {
    const { wrapper } = await failed({ jobs: ROW })
    expect(wrapper.find('.queue-failed-attempts').text()).toBe('2/3')
    expect(wrapper.find('.queue-failed-err').text()).toBe('boom')
    expect(wrapper.find('.queue-failed-title').text()).toContain('(1)')
  })

  it('shows no action buttons when there is nothing to act on', async () => {
    const { wrapper } = await failed()
    expect(wrapper.find('.queue-failed-retry-all').exists()).toBe(false)
    expect(wrapper.find('.queue-jobs-purge').exists()).toBe(false)
  })

  it('surfaces a load failure', async () => {
    const { wrapper } = await failed({ jobs: () => Promise.reject(new Error('down')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('Load failed: down')
  })

  it('retries all, and says how many were skipped', async () => {
    const { wrapper, client, confirmer } = await failed({ jobs: ROW, retryAllByStatus: 0 })
    await wrapper.find('.queue-failed-retry-all').trigger('click')
    // Across every queue it asks first.
    expect(client.retryAllByStatus).not.toHaveBeenCalled()
    confirmer.pending.value!.onConfirm()
    await settle(wrapper)
    expect(client.retryAllByStatus).toHaveBeenCalledWith({ status: 'failed', queue_name: null })
    expect(wrapper.find('.queue-panel-note').text()).toContain('skipped 1')
  })

  it('reports a retry-all that failed', async () => {
    const { wrapper, confirmer } = await failed({
      jobs: ROW,
      retryAllByStatus: () => Promise.reject(new Error('nope')),
    })
    await wrapper.find('.queue-failed-retry-all').trigger('click')
    confirmer.pending.value!.onConfirm()
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('Retry all failed: nope')
  })

  it('retries one row', async () => {
    const { wrapper, client } = await failed({ jobs: ROW })
    await wrapper.find('.queue-failed-retry').trigger('click')
    await settle(wrapper)
    expect(client.retry).toHaveBeenCalledWith({ ids: ['job-1'] })
  })

  it('reports a single retry that failed', async () => {
    const { wrapper } = await failed({ jobs: ROW, retry: () => Promise.reject('flat') })
    await wrapper.find('.queue-failed-retry').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('Retry failed: flat')
  })

  it('opens the drawer on the row, but not from the retry button', async () => {
    const { wrapper } = await failed({ jobs: ROW })
    // The emits belong to the panel, not to the harness parent that mounted it.
    const panel = wrapper.findComponent(FailedPanel)
    await wrapper.find('.queue-failed-retry').trigger('click')
    expect(panel.emitted('inspect')).toBeUndefined()
    await wrapper.find('.queue-failed-row').trigger('click')
    expect(panel.emitted('inspect')).toEqual([['job-1']])
  })

  it('purges only once the operator confirms', async () => {
    const { wrapper, client, confirmer } = await failed({ jobs: ROW })
    await wrapper.find('.queue-jobs-purge').trigger('click')
    expect(client.removeByStatus).not.toHaveBeenCalled()
    confirmer.pending.value!.onConfirm()
    await settle(wrapper)
    expect(client.removeByStatus).toHaveBeenCalledWith({ status: 'failed', queue_name: null })
  })

  it('reports a purge that failed', async () => {
    const { wrapper, confirmer } = await failed({
      jobs: ROW,
      removeByStatus: () => Promise.reject(new Error('locked')),
    })
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value!.onConfirm()
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('Purge failed: locked')
  })

  it('dates a row by the last thing that happened to it', async () => {
    const { wrapper } = await failed({
      jobs: {
        ...ROW,
        rows: [
          jobRow({ id: 'a', completed_at: '2026-08-22T11:03:04Z' }),
          jobRow({ id: 'b', completed_at: null, started_at: '2026-08-22T11:02:03Z' }),
          jobRow({ id: 'c', completed_at: null, started_at: null }),
        ],
      },
    })
    // Three distinct times, so the fallback chain is picking a different field each row.
    const seen = wrapper.findAll('td:nth-child(5)').map((c) => c.text())
    expect(new Set(seen).size).toBe(3)
  })
})

async function scheduled(over = {}) {
  const mounted = mountPanel(ScheduledTab, {}, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

describe('ScheduledTab', () => {
  it('says so when nothing is queued for later', async () => {
    const { wrapper } = await scheduled()
    expect(wrapper.find('.queue-empty').text()).toContain('Nothing scheduled')
  })

  it('surfaces a load failure', async () => {
    const { wrapper } = await scheduled({ scheduled: () => Promise.reject(new Error('gone')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('Scheduled load: gone')
  })

  it('advances a row to now', async () => {
    const { wrapper, client } = await scheduled({ scheduled: [jobRow({ status: 'scheduled' })] })
    await wrapper.find('.queue-scheduled-run-now').trigger('click')
    await settle(wrapper)
    expect(client.runNow).toHaveBeenCalledWith('job-1')
    expect(wrapper.find('.queue-panel-note').exists()).toBe(false)
  })

  it('says when the row was already gone, rather than nothing', async () => {
    const { wrapper } = await scheduled({
      scheduled: [jobRow({ status: 'scheduled' })],
      runNow: false,
    })
    await wrapper.find('.queue-scheduled-run-now').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-note').text()).toContain('no longer pending')
  })

  it('reports a run-now that failed', async () => {
    const { wrapper } = await scheduled({
      scheduled: [jobRow({ status: 'scheduled' })],
      runNow: () => Promise.reject(new Error('busy')),
    })
    await wrapper.find('.queue-scheduled-run-now').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-note').text()).toContain('Run now failed: busy')
  })
})
