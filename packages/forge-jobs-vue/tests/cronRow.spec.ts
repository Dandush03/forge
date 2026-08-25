/**
 * One recurring schedule and the four things an operator can do to it.
 *
 * Each button has its own in-flight flag, so each gets its own failure test: a
 * schedule that silently refused to pause is the worst outcome here, because the
 * row keeps claiming it is running.
 */
import { describe, expect, it, vi } from 'vitest'

import CronRow from '../src/panel/CronRow.vue'
import CronTab from '../src/panel/CronTab.vue'
import { cronRow, mountPanel, settle, stubClient } from './harness'

const NOW = Date.parse('2026-08-22T12:00:00Z')

async function row(over = {}, props = {}) {
  const mounted = mountPanel(CronRow, { row: cronRow(), now: NOW, ...props }, stubClient(over))
  await settle(mounted.wrapper)
  return mounted
}

describe('CronRow', () => {
  it('names the cadence, the kind and the queue', async () => {
    const { wrapper } = await row()
    expect(wrapper.find('.queue-cron-name').text()).toBe('nightly')
    expect(wrapper.find('.queue-cron-meta').text()).toContain('queue: default')
    expect(wrapper.find<HTMLInputElement>('.queue-cron-expr-input').element.value).toBe('0 3 * * *')
  })

  it('says "(router)" when no queue is pinned', async () => {
    const { wrapper } = await row({}, { row: cronRow({ queue_name: null }) })
    expect(wrapper.find('.queue-cron-meta').text()).toContain('queue: (router)')
  })

  it('marks a paused schedule', async () => {
    const { wrapper } = await row({}, { row: cronRow({ enabled: false }) })
    expect(wrapper.find('.queue-cron-row').classes()).toContain('is-paused')
    expect(wrapper.find('.queue-cron-dot').classes()).toContain('is-off')
    expect(wrapper.find('.queue-cron-toggle').text()).toBe('Resume')
  })

  it('pauses a running schedule', async () => {
    const { wrapper, client } = await row()
    await wrapper.find('.queue-cron-toggle').trigger('click')
    await settle(wrapper)
    expect(client.setCronEnabled).toHaveBeenCalledWith('nightly', { enabled: false })
    expect(wrapper.findComponent(CronRow).emitted('change')).toHaveLength(1)
  })

  it('reports a pause that failed', async () => {
    const { wrapper } = await row({ setCronEnabled: () => Promise.reject(new Error('locked')) })
    await wrapper.find('.queue-cron-toggle').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-save-err').text()).toContain('Pause/resume failed: locked')
  })

  it('saves an edited expression', async () => {
    const { wrapper, client } = await row()
    await wrapper.find('.queue-cron-expr-input').setValue('*/5 * * * *')
    await wrapper.find('.queue-cron-save').trigger('click')
    await settle(wrapper)
    expect(client.setCronExpr).toHaveBeenCalledWith('nightly', { expr: '*/5 * * * *' })
  })

  it('CONTROL: an unchanged expression costs no round trip', async () => {
    const { wrapper, client } = await row()
    await wrapper.find('.queue-cron-expr-input').setValue('  0 3 * * *  ')
    await wrapper.find('.queue-cron-save').trigger('click')
    await settle(wrapper)
    expect(client.setCronExpr).not.toHaveBeenCalled()
  })

  it('reports a save that failed', async () => {
    const { wrapper } = await row({ setCronExpr: () => Promise.reject(new Error('bad cron')) })
    await wrapper.find('.queue-cron-expr-input').setValue('nonsense')
    await wrapper.find('.queue-cron-save').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-save-err').text()).toContain('Save failed: bad cron')
  })

  it('follows the server while the operator is not editing', async () => {
    const { wrapper } = await row()
    await wrapper.setProps({ row: cronRow({ cron_expr: '0 4 * * *' }), now: NOW })
    await settle(wrapper)
    expect(wrapper.find<HTMLInputElement>('.queue-cron-expr-input').element.value).toBe('0 4 * * *')
  })

  it('CONTROL: a half-typed edit survives the poll that would overwrite it', async () => {
    const { wrapper } = await row()
    await wrapper.find('.queue-cron-expr-input').setValue('*/5')
    await wrapper.setProps({ row: cronRow({ cron_expr: '0 4 * * *' }), now: NOW })
    await settle(wrapper)
    expect(wrapper.find<HTMLInputElement>('.queue-cron-expr-input').element.value).toBe('*/5')
  })

  it('turns dedupe on', async () => {
    const { wrapper, client } = await row()
    await wrapper.find('.queue-cron-dedupe input').setValue(true)
    await settle(wrapper)
    expect(client.setCronDedupe).toHaveBeenCalledWith('nightly', { dedupe: true })
  })

  it('turns dedupe off again', async () => {
    const { wrapper, client } = await row({}, { row: cronRow({ dedupe_key: 'nightly' }) })
    await wrapper.find('.queue-cron-dedupe input').setValue(false)
    await settle(wrapper)
    expect(client.setCronDedupe).toHaveBeenCalledWith('nightly', { dedupe: false })
  })

  it('puts the checkbox back when the write failed', async () => {
    const { wrapper } = await row({ setCronDedupe: () => Promise.reject(new Error('nope')) })
    const box = wrapper.find<HTMLInputElement>('.queue-cron-dedupe input')
    await box.setValue(true)
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-save-err').text()).toContain('Dedupe change failed: nope')
    // The browser already flipped it on click and nothing re-asserts the bound value.
    expect(box.element.checked).toBe(false)
  })

  it('fires one job now, and says so for a beat', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper, client } = await row()
      await wrapper.find('.queue-cron-run').trigger('click')
      await settle(wrapper)
      expect(client.triggerCron).toHaveBeenCalledWith('nightly')
      expect(wrapper.find('.queue-cron-run').text()).toBe('Queued ✓')
      vi.advanceTimersByTime(1500)
      await settle(wrapper)
      expect(wrapper.find('.queue-cron-run').text()).toBe('Run now')
    } finally {
      vi.useRealTimers()
    }
  })

  it('drops the flash timer on unmount rather than firing into a dead component', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = await row()
      await wrapper.find('.queue-cron-run').trigger('click')
      await settle(wrapper)
      wrapper.unmount()
      expect(() => vi.advanceTimersByTime(1500)).not.toThrow()
    } finally {
      vi.useRealTimers()
    }
  })

  it('CONTROL: unmounting without a fire clears nothing', async () => {
    const { wrapper } = await row()
    expect(() => wrapper.unmount()).not.toThrow()
  })

  it('reports a manual fire that failed', async () => {
    const { wrapper } = await row({ triggerCron: () => Promise.reject(new Error('full')) })
    await wrapper.find('.queue-cron-run').trigger('click')
    await settle(wrapper)
    expect(wrapper.find('.queue-cron-save-err').text()).toContain('Run now failed: full')
  })

  it('surfaces the last error the schedule hit', async () => {
    const { wrapper } = await row({}, { row: cronRow({ last_error: 'handler panicked' }) })
    expect(wrapper.find('.queue-cron-err').text()).toContain('handler panicked')
  })
})

describe('CronTab', () => {
  it('says so when nothing recurring is configured', async () => {
    const { wrapper } = mountPanel(CronTab, {}, stubClient())
    await settle(wrapper)
    expect(wrapper.find('.queue-empty').exists()).toBe(true)
  })

  it('surfaces a load failure', async () => {
    const { wrapper } = mountPanel(CronTab, {}, stubClient({ cron: () => Promise.reject(new Error('no table')) }))
    await settle(wrapper)
    expect(wrapper.find('.queue-panel-err').text()).toContain('Cron load: no table')
    // Not "nothing is configured" — an outage and an empty list must not read the same.
    expect(wrapper.find('.queue-empty').exists()).toBe(false)
  })

  it('refetches and tells the panel when a row changes something', async () => {
    const client = stubClient({ cron: [cronRow()] })
    const { wrapper } = mountPanel(CronTab, {}, client)
    await settle(wrapper)
    expect(client.cron).toHaveBeenCalledTimes(1)
    await wrapper.find('.queue-cron-toggle').trigger('click')
    await settle(wrapper)
    expect(client.cron).toHaveBeenCalledTimes(2)
    expect(wrapper.findComponent(CronTab).emitted('change')).toHaveLength(1)
  })
})
