/**
 * The panel's context: the confirmer, and what happens without a client.
 */
import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h } from 'vue'

import type { QueueClient } from '../src/api/client'
import { createConfirmer, useConfirmer, useQueueClient } from '../src/panel/context'
import { provideQueuePanel } from '../src/panel'

describe('createConfirmer', () => {
  it('starts with nothing pending', () => {
    expect(createConfirmer().pending.value).toBeNull()
  })

  it('queues a request without running it', () => {
    const onConfirm = vi.fn()
    const confirmer = createConfirmer()
    confirmer.ask('Delete everything?', 'Delete', onConfirm)
    expect(confirmer.pending.value?.message).toBe('Delete everything?')
    expect(onConfirm).not.toHaveBeenCalled()
  })

  it('replaces a pending request rather than stacking them', () => {
    const confirmer = createConfirmer()
    confirmer.ask('first', 'A', vi.fn())
    confirmer.ask('second', 'B', vi.fn())
    expect(confirmer.pending.value?.message).toBe('second')
  })
})

describe('useQueueClient', () => {
  it('throws, rather than rendering a panel that looks like an empty queue', () => {
    const Child = defineComponent({
      setup() {
        useQueueClient()
        return () => h('div')
      },
    })
    expect(() => mount(Child)).toThrow(/no QueueClient provided/)
  })

  it('returns what the host provided', () => {
    const client = {} as QueueClient
    let seen: QueueClient | null = null
    const Child = defineComponent({
      setup() {
        seen = useQueueClient()
        return () => h('div')
      },
    })
    const app = createApp(defineComponent({ render: () => h(Child) }))
    provideQueuePanel(app, client)
    app.mount(document.createElement('div'))
    expect(seen).toBe(client)
  })
})

describe('useConfirmer', () => {
  it('throws when the host forgot to wire the panel', () => {
    const Child = defineComponent({
      setup() {
        useConfirmer()
        return () => h('div')
      },
    })
    expect(() => mount(Child)).toThrow(/no Confirmer provided/)
  })

  it('is wired by provideQueuePanel', () => {
    let ok = false
    const Child = defineComponent({
      setup() {
        ok = useConfirmer().pending.value === null
        return () => h('div')
      },
    })
    const app = createApp(defineComponent({ render: () => h(Child) }))
    provideQueuePanel(app, {} as QueueClient)
    app.mount(document.createElement('div'))
    expect(ok).toBe(true)
  })
})
