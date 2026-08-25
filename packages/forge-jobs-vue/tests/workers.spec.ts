/**
 * The Workers tab: what each live process declared, and which queues nobody covers.
 *
 * The unassigned-queue banner is the reason this tab exists, so it gets a control:
 * the same mount with every queue covered must not show it.
 */
import { describe, expect, it } from 'vitest'

import WorkersTab from '../src/panel/WorkersTab.vue'
import { mountPanel, settle, stubClient, workerRow } from './harness'

async function workers(over = {}) {
  const mounted = mountPanel(WorkersTab, {}, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

describe('WorkersTab', () => {
  it('says so when nothing is running', async () => {
    const { wrapper } = await workers()
    expect(wrapper.find('.queue-empty').text()).toContain('No worker processes are running')
  })

  it('surfaces a load failure', async () => {
    const { wrapper } = await workers({ workers: () => Promise.reject(new Error('no route')) })
    expect(wrapper.find('.queue-panel-err').text()).toContain('Could not load workers: no route')
  })

  it('names the queues no live worker is consuming', async () => {
    const { wrapper } = await workers({
      workers: { workers: [workerRow()], unassigned_queues: ['reports', 'mail'] },
    })
    const banner = wrapper.find('.worker-unassigned')
    expect(banner.text()).toContain('reports, mail')
    expect(banner.attributes('role')).toBe('alert')
  })

  it('CONTROL: no banner when every queue has a consumer', async () => {
    const { wrapper } = await workers({
      workers: { workers: [workerRow()], unassigned_queues: [] },
    })
    expect(wrapper.find('.worker-unassigned').exists()).toBe(false)
  })

  it('grades the heartbeat dot in three steps', async () => {
    const { wrapper } = await workers({
      workers: {
        workers: [
          workerRow({ host_id: 'fresh', heartbeat_age_seconds: 30 }),
          workerRow({ host_id: 'late', heartbeat_age_seconds: 90 }),
          workerRow({ host_id: 'gone', heartbeat_age_seconds: 91 }),
        ],
        unassigned_queues: [],
      },
    })
    const dots = wrapper.findAll('.worker-dot').map((d) => d.classes().join(' '))
    expect(dots[0]).toContain('is-ok')
    expect(dots[1]).toContain('is-warn')
    expect(dots[2]).toContain('is-down')
  })

  it('shows the slot count only when the rebalancer gave the queue any', async () => {
    const { wrapper } = await workers({
      workers: {
        workers: [
          workerRow({
            queues: ['default', 'mail'],
            slots: [{ queue_name: 'default', slots: 3 }],
          }),
        ],
        unassigned_queues: [],
      },
    })
    const chips = wrapper.findAll('.worker-queue-chip').map((c) => c.text())
    expect(chips).toEqual(['default ×3', 'mail'])
  })

  it('prefers the worker name, keeping the host id beside it', async () => {
    const { wrapper } = await workers({
      workers: {
        workers: [workerRow({ worker_name: 'reporter-1', host_id: 'box-9' })],
        unassigned_queues: [],
      },
    })
    expect(wrapper.find('.worker-card-name').text()).toBe('reporter-1')
    expect(wrapper.find('.worker-card-host').text()).toBe('box-9')
  })

  it('falls back to the host id when the process is unnamed', async () => {
    const { wrapper } = await workers({
      workers: {
        workers: [workerRow({ worker_name: null, host_id: 'box-9' })],
        unassigned_queues: [],
      },
    })
    expect(wrapper.find('.worker-card-name').text()).toBe('box-9')
    expect(wrapper.find('.worker-card-host').exists()).toBe(false)
  })

  it('says when a process declared no queues at all', async () => {
    const { wrapper } = await workers({
      workers: {
        workers: [workerRow({ queues: [], slots: [] })],
        unassigned_queues: [],
      },
    })
    expect(wrapper.find('.worker-queue-none').text()).toBe('no queues declared')
  })
})
