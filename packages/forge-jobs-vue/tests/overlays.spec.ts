/**
 * The two overlays, driven the way an operator drives them.
 *
 * These assert the contract a `role="dialog"` div does not get for free, and that
 * the panel gives the host back what it borrowed: Escape closes, focus starts
 * inside and comes back out to whatever opened it, and `overlay-open` is removed
 * even when the panel is unmounted with the drawer still up — otherwise the host
 * is left scroll-locked with no way to say so.
 */
import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import type { Ref } from 'vue'
import { defineComponent, h, provide, ref } from 'vue'

import ConfirmModal from '../src/panel/ConfirmModal.vue'
import JobInspector from '../src/panel/JobInspector.vue'
import type { StubClient } from './harness'
import { CONFIRMER, POLL_INTERVAL, QUEUE_CLIENT, REFRESH_TICK, createConfirmer } from '../src/panel/context'
import { jobRow, mountPanel, settle, stubClient } from './harness'

const escape = () => document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }))
const press = (key: string, over: Partial<KeyboardEventInit> = {}) =>
  document.dispatchEvent(new KeyboardEvent('keydown', { key, cancelable: true, ...over }))

const locked = () => document.documentElement.classList.contains('overlay-open')

/** A control outside the overlay, focused, standing in for whatever opened it. */
function opener(): HTMLElement {
  const button = document.createElement('button')
  document.body.append(button)
  button.focus()
  return button
}

/**
 * The drawer under a host that owns the selection, which is how it is really used:
 * the panel clears `selected` when the drawer emits `close`.
 */
function mountDrawer(selected: Ref<string | null>, client: StubClient) {
  return mount(
    defineComponent({
      setup() {
        provide(QUEUE_CLIENT, client)
        provide(CONFIRMER, createConfirmer())
        provide(POLL_INTERVAL, ref(0))
        provide(REFRESH_TICK, ref(0))
        return () =>
          h(JobInspector, {
            selected: selected.value,
            onClose: () => {
              selected.value = null
            },
          })
      },
    }),
    { attachTo: document.body },
  )
}

const inspected = () => stubClient({ inspect: { row: jobRow(), payload: {}, error_history: [] } })

afterEach(() => {
  document.documentElement.classList.remove('overlay-open')
  document.body.innerHTML = ''
})

describe('the confirmation modal', () => {
  it('locks the host, starts on Cancel, and gives focus back on Escape', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    const before = opener()

    confirmer.ask('Delete 12 jobs?', 'Delete', () => {})
    await settle(wrapper)
    expect(locked()).toBe(true)
    expect(document.activeElement).toBe(wrapper.find('.queue-confirm-cancel').element)

    escape()
    await settle(wrapper)
    expect(confirmer.pending.value).toBeNull()
    expect(locked()).toBe(false)
    expect(document.activeElement).toBe(before)
  })

  it('keeps Tab inside itself', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    confirmer.ask('Delete 12 jobs?', 'Delete', () => {})
    await settle(wrapper)

    // Forward off the affirmative button — the last stop — comes back to Cancel.
    ;(wrapper.find('.queue-confirm-go').element as HTMLElement).focus()
    press('Tab')
    await settle(wrapper)
    expect(document.activeElement).toBe(wrapper.find('.queue-confirm-cancel').element)
  })

  it('ignores a key that is neither Escape nor Tab', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    confirmer.ask('Delete 12 jobs?', 'Delete', () => {})
    await settle(wrapper)

    press('a')
    await settle(wrapper)
    expect(confirmer.pending.value).not.toBeNull()
  })

  it('unlocks the host when the panel goes away with it open', async () => {
    const { wrapper, confirmer } = mountPanel(ConfirmModal)
    confirmer.ask('Delete 12 jobs?', 'Delete', () => {})
    await settle(wrapper)
    expect(locked()).toBe(true)

    wrapper.unmount()
    expect(locked()).toBe(false)
  })
})

describe('the job drawer', () => {
  it('locks the host and starts focus on the dialog itself', async () => {
    const selected = ref<string | null>(null)
    const wrapper = mountDrawer(selected, inspected())
    await settle(wrapper)
    // Closed: nothing borrowed, nothing to give back.
    expect(locked()).toBe(false)

    selected.value = 'job-1'
    await settle(wrapper)
    expect(locked()).toBe(true)
    expect(document.activeElement).toBe(wrapper.find('.queue-drawer').element)
  })

  it('closes on Escape and returns focus to the row that opened it', async () => {
    const selected = ref<string | null>(null)
    const wrapper = mountDrawer(selected, inspected())
    const before = opener()

    selected.value = 'job-1'
    await settle(wrapper)
    escape()
    await settle(wrapper)

    expect(selected.value).toBeNull()
    expect(locked()).toBe(false)
    expect(document.activeElement).toBe(before)
  })

  it('stops hearing keys once it is closed', async () => {
    const selected = ref<string | null>(null)
    const wrapper = mountDrawer(selected, inspected())
    selected.value = 'job-1'
    await settle(wrapper)
    escape()
    await settle(wrapper)

    // A second Escape belongs to whatever is behind the drawer. The listener is
    // bound to the open dialog's lifetime, so there is nothing left to hear it.
    const stray = opener()
    escape()
    await settle(wrapper)
    expect(document.activeElement).toBe(stray)
  })

  it('keeps Tab inside itself', async () => {
    const selected = ref<string | null>(null)
    const wrapper = mountDrawer(selected, inspected())
    selected.value = 'job-1'
    await settle(wrapper)

    const stops = wrapper.find('.queue-drawer').element.querySelectorAll<HTMLElement>('button:not([disabled])')
    const first = stops[0]!
    const last = stops[stops.length - 1]!
    last.focus()
    press('Tab')
    await settle(wrapper)
    expect(document.activeElement).toBe(first)

    press('Tab', { shiftKey: true })
    await settle(wrapper)
    expect(document.activeElement).toBe(last)
  })

  it('leaves the host alone when it is unmounted closed', async () => {
    const selected = ref<string | null>(null)
    const wrapper = mountDrawer(selected, inspected())
    await settle(wrapper)
    wrapper.unmount()
    expect(locked()).toBe(false)
  })
})
