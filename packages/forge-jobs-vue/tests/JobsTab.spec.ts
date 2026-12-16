/**
 * The Jobs tab, mounted.
 *
 * The purge cases are the ones that matter: the button has to follow the active
 * sub-tab and the queue filter, and it has to go through the modal rather than
 * firing on the click.
 */
import { describe, expect, it } from 'vitest'

import JobRows from '../src/panel/JobRows.vue'
import JobsTab from '../src/panel/JobsTab.vue'
import { jobRow, mountPanel, queueRow, settle, stubClient } from './harness'

/** A tab over `rows`, already settled. */
async function tab(over: Record<string, unknown> = {}) {
  const mounted = mountPanel(JobsTab, {}, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

describe('the jobs table', () => {
  it('renders a row per job', async () => {
    const { wrapper } = await tab({
      jobs: { rows: [jobRow(), jobRow({ id: 'job-2' })], total: 2, limit: 50, offset: 0 },
    })
    expect(wrapper.findAll('.queue-jobs-row')).toHaveLength(2)
    expect(wrapper.find('.queue-jobs-total').text()).toBe('2 matching')
  })

  it('says so when nothing matches', async () => {
    const { wrapper } = await tab()
    expect(wrapper.find('.queue-empty').text()).toBe('No jobs match these filters.')
  })

  it('surfaces a load failure instead of an empty table', async () => {
    const { wrapper } = await tab({ jobs: () => Promise.reject(new Error('backend down')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('backend down')
  })

  it('offers the queues the host reports', async () => {
    const { wrapper } = await tab({ queueOverview: [queueRow({ name: 'mail' })] })
    const options = wrapper.findAll('.queue-filter').at(0)!.findAll('option')
    expect(options.map((o) => o.text())).toEqual(['All queues', 'mail'])
  })

  it('narrows the kinds to the queue that was picked', async () => {
    const { wrapper, client } = await tab({
      queueOverview: [queueRow({ name: 'mail' })],
      kinds: ['send'],
    })
    await wrapper.findAll('.queue-filter').at(0)!.setValue('mail')
    await settle(wrapper)
    expect(client.kinds).toHaveBeenCalledWith({ queue_name: 'mail' })
  })

  it('asks for all kinds again when the queue filter clears', async () => {
    const { wrapper, client } = await tab({ queueOverview: [queueRow({ name: 'mail' })] })
    await wrapper.findAll('.queue-filter').at(0)!.setValue('mail')
    await settle(wrapper)
    await wrapper.findAll('.queue-filter').at(0)!.setValue('')
    await settle(wrapper)
    expect(client.kinds).toHaveBeenLastCalledWith(undefined)
  })

  it('sends the kind that was picked', async () => {
    const { wrapper, client } = await tab({ kinds: ['send'] })
    await wrapper.findAll('.queue-filter').at(1)!.setValue('send')
    await settle(wrapper)
    expect(client.jobs).toHaveBeenLastCalledWith(
      expect.objectContaining({ filter: expect.objectContaining({ kinds: ['send'] }) }),
    )
  })

  it('sends the sub-tab as a status filter', async () => {
    const { wrapper, client } = await tab()
    await wrapper.findAll('.queue-subtab').at(1)!.trigger('click')
    await settle(wrapper)
    expect(client.jobs).toHaveBeenLastCalledWith(
      expect.objectContaining({ filter: expect.objectContaining({ statuses: ['pending'] }) }),
    )
  })

  it('clears every filter at once', async () => {
    const { wrapper } = await tab()
    await wrapper.find('.queue-filter-search').setValue('needle')
    await wrapper.find('.queue-jobs-clear').trigger('click')
    await settle(wrapper)
    expect((wrapper.find('.queue-filter-search').element as HTMLInputElement).value).toBe('')
  })
})

describe('paging', () => {
  /** A tab over 120 jobs, so there are three pages. */
  const many = { jobs: { rows: [jobRow()], total: 120, limit: 50, offset: 0 } }

  it('cannot go back from the first page', async () => {
    const { wrapper } = await tab(many)
    expect(wrapper.findAll('.queue-page-btn').at(0)!.attributes('disabled')).toBeDefined()
  })

  it('advances by a page', async () => {
    const { wrapper, client } = await tab(many)
    await wrapper.findAll('.queue-page-btn').at(1)!.trigger('click')
    await settle(wrapper)
    expect(client.jobs).toHaveBeenLastCalledWith(expect.objectContaining({ offset: 50 }))
  })

  it('ignores a Next click that beat the button being disabled', async () => {
    const { wrapper, client } = await tab({
      jobs: { rows: [jobRow()], total: 1, limit: 50, offset: 0 },
    })
    const asked = client.jobs.mock.calls.length
    const next = wrapper.findAll('.queue-page-btn').at(1)!
    next.element.removeAttribute('disabled')
    await next.trigger('click')
    await settle(wrapper)
    expect(client.jobs.mock.calls).toHaveLength(asked)
  })

  it('and back again', async () => {
    const { wrapper, client } = await tab(many)
    await wrapper.findAll('.queue-page-btn').at(1)!.trigger('click')
    await settle(wrapper)
    await wrapper.findAll('.queue-page-btn').at(0)!.trigger('click')
    await settle(wrapper)
    expect(client.jobs).toHaveBeenLastCalledWith(expect.objectContaining({ offset: 0 }))
  })

  it('stops at the last page', async () => {
    const { wrapper } = await tab({
      jobs: { rows: [jobRow()], total: 10, limit: 50, offset: 0 },
    })
    expect(wrapper.findAll('.queue-page-btn').at(1)!.attributes('disabled')).toBeDefined()
  })
})

describe('selection', () => {
  const two = { jobs: { rows: [jobRow(), jobRow({ id: 'job-2' })], total: 2, limit: 50, offset: 0 } }

  it('ticks one row without opening it', async () => {
    const { wrapper } = await tab(two)
    await wrapper.findAll('.queue-jobs-checkcol input').at(1)!.trigger('change')
    expect(wrapper.find('.queue-jobs-selected').text()).toBe('Selected 1')
    expect(wrapper.emitted('inspect')).toBeUndefined()
  })

  it('does not open a job when its checkbox cell is clicked', async () => {
    const { wrapper } = await tab(two)
    const rows = wrapper.findComponent(JobRows)
    await wrapper.findAll('.queue-jobs-checkcol').at(1)!.trigger('click')
    expect(rows.emitted('inspect')).toBeUndefined()
    await wrapper.findAll('.queue-jobs-row').at(0)!.trigger('click')
    expect(rows.emitted('inspect')).toHaveLength(1)
  })

  it('ticks the whole page, and unticks it', async () => {
    const { wrapper } = await tab(two)
    const all = wrapper.findAll('.queue-jobs-checkcol input').at(0)!
    await all.setValue(true)
    expect(wrapper.find('.queue-jobs-selected').text()).toBe('Selected 2')
    await all.setValue(false)
    expect(wrapper.find('.queue-jobs-selected').text()).toBe('Selected 0')
  })

  it('sends a small bulk action straight through', async () => {
    const { wrapper, client } = await tab(two)
    await wrapper.findAll('.queue-jobs-checkcol input').at(1)!.trigger('change')
    await wrapper.findAll('.queue-bulk-btn').at(0)!.trigger('click')
    await settle(wrapper)
    expect(client.retry).toHaveBeenCalledWith({ ids: ['job-1'] })
  })

  it('opens a row on click', async () => {
    const { wrapper } = await tab(two)
    await wrapper.findAll('.queue-jobs-row').at(0)!.trigger('click')
    expect(wrapper.findComponent(JobsTab).emitted('inspect')?.[0]).toEqual(['job-1'])
  })
})

describe('purge', () => {
  it('offers done rows by default, and leaves the rest alone', async () => {
    const { wrapper } = await tab()
    expect(wrapper.find('.queue-jobs-purge').text()).toBe('Purge done')
  })

  it('follows the status sub-tab', async () => {
    const { wrapper } = await tab()
    await wrapper.findAll('.queue-subtab').at(1)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-jobs-purge').text()).toBe('Purge pending')
  })

  it('asks before deleting anything', async () => {
    const { wrapper, client, confirmer } = await tab()
    await wrapper.find('.queue-jobs-purge').trigger('click')
    expect(client.removeDoneOlderThan).not.toHaveBeenCalled()
    expect(confirmer.pending.value?.message).toContain('across every queue')
  })

  it('deletes done rows with a zero-day window once confirmed', async () => {
    const { wrapper, client, confirmer } = await tab()
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(client.removeDoneOlderThan).toHaveBeenCalledWith({ days: 0, queue_name: null })
  })

  it('routes a picked status to the by-status delete instead', async () => {
    const { wrapper, client, confirmer } = await tab()
    await wrapper.findAll('.queue-subtab').at(5)!.trigger('click')
    await settle(wrapper)
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(client.removeByStatus).toHaveBeenCalledWith({ status: 'dead', queue_name: null })
  })

  it('scopes to the queue filter, rather than emptying every queue', async () => {
    const { wrapper, client, confirmer } = await tab({
      queueOverview: [queueRow({ name: 'mail' })],
    })
    await wrapper.findAll('.queue-filter').at(0)!.setValue('mail')
    await settle(wrapper)
    expect(wrapper.find('.queue-jobs-purge').text()).toBe('Purge done in mail')
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(client.removeDoneOlderThan).toHaveBeenCalledWith({ days: 0, queue_name: 'mail' })
  })

  it('reports a purge that failed', async () => {
    const { wrapper, confirmer } = await tab({
      removeDoneOlderThan: () => Promise.reject(new Error('locked')),
    })
    await wrapper.find('.queue-jobs-purge').trigger('click')
    confirmer.pending.value?.onConfirm()
    await settle(wrapper)
    expect(wrapper.text()).toContain('purge failed: locked')
  })
})

describe('failures', () => {
  it('reports a bulk action that failed', async () => {
    const { wrapper } = await tab({
      jobs: { rows: [jobRow()], total: 1, limit: 50, offset: 0 },
      remove: () => Promise.reject(new Error('busy')),
    })
    await wrapper.findAll('.queue-jobs-checkcol input').at(1)!.trigger('change')
    await wrapper.findAll('.queue-bulk-btn').at(2)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.text()).toContain('bulk delete failed: busy')
  })

  it('tells the panel when a bulk action lands', async () => {
    const { wrapper } = await tab({
      jobs: { rows: [jobRow()], total: 1, limit: 50, offset: 0 },
    })
    await wrapper.findAll('.queue-jobs-checkcol input').at(1)!.trigger('change')
    await wrapper.findAll('.queue-bulk-btn').at(1)!.trigger('click')
    await settle(wrapper)
    expect(wrapper.findComponent(JobsTab).emitted('change')).toBeTruthy()
  })
})
