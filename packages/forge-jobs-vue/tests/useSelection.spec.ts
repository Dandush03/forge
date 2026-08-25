/**
 * The ticked set, and what a bulk action does with it.
 */
import { describe, expect, it, vi } from 'vitest'

import type { QueueClient } from '../src/api/client'
import { createConfirmer } from '../src/panel/context'
import { CONFIRM_THRESHOLD } from '../src/panel/jobs'
import { runBulk, useSelection } from '../src/panel/useSelection'

/** A client that records what it was asked to do. */
function stubClient() {
  return {
    retry: vi.fn().mockResolvedValue(1),
    requeue: vi.fn().mockResolvedValue(1),
    remove: vi.fn().mockResolvedValue(1),
  } as unknown as QueueClient & {
    retry: ReturnType<typeof vi.fn>
    requeue: ReturnType<typeof vi.fn>
    remove: ReturnType<typeof vi.fn>
  }
}

/** A selection holding `n` synthetic ids. */
function selectionOf(n: number) {
  const selection = useSelection()
  selection.setAll(Array.from({ length: n }, (_, i) => `job-${i}`))
  return selection
}

describe('useSelection', () => {
  it('starts empty', () => {
    expect(useSelection().count()).toBe(0)
  })

  it('toggles an id in and back out', () => {
    const selection = useSelection()
    selection.toggle('a')
    expect(selection.ids.value.has('a')).toBe(true)
    selection.toggle('a')
    expect(selection.ids.value.has('a')).toBe(false)
  })

  it('replaces the whole set, rather than adding to it', () => {
    const selection = useSelection()
    selection.setAll(['a', 'b'])
    selection.setAll(['c'])
    expect([...selection.ids.value]).toEqual(['c'])
  })

  it('clears', () => {
    const selection = selectionOf(3)
    selection.clear()
    expect(selection.count()).toBe(0)
  })

  it('replaces the set object so a watcher sees the change', () => {
    // Mutating a Set in place does not trip Vue's reactivity for a plain `ref`.
    const selection = useSelection()
    const before = selection.ids.value
    selection.toggle('a')
    expect(selection.ids.value).not.toBe(before)
  })
})

describe('runBulk', () => {
  /** The pieces a bulk run needs, with spies on the outcomes. */
  function ctx(count: number) {
    const client = stubClient()
    const confirmer = createConfirmer()
    const onDone = vi.fn()
    const onError = vi.fn()
    return { client, confirmer, selection: selectionOf(count), onDone, onError }
  }

  it('does nothing at all with an empty selection', async () => {
    const c = ctx(0)
    await runBulk(c, 'delete')
    expect(c.client.remove).not.toHaveBeenCalled()
    expect(c.confirmer.pending.value).toBeNull()
  })

  it('sends the ids for a small selection without asking', async () => {
    const c = ctx(3)
    await runBulk(c, 'retry')
    expect(c.client.retry).toHaveBeenCalledWith({ ids: ['job-0', 'job-1', 'job-2'] })
    expect(c.onDone).toHaveBeenCalled()
    expect(c.selection.count()).toBe(0)
  })

  it('routes each action to its own call', async () => {
    const c = ctx(1)
    await runBulk(c, 'requeue')
    expect(c.client.requeue).toHaveBeenCalled()
    c.selection.setAll(['job-0'])
    await runBulk(c, 'delete')
    expect(c.client.remove).toHaveBeenCalled()
  })

  it('asks first past the threshold, and does nothing until answered', async () => {
    const c = ctx(CONFIRM_THRESHOLD + 1)
    await runBulk(c, 'delete')
    expect(c.client.remove).not.toHaveBeenCalled()
    expect(c.confirmer.pending.value?.confirmLabel).toBe('Delete')
    c.confirmer.pending.value?.onConfirm()
    await vi.waitFor(() => expect(c.client.remove).toHaveBeenCalled())
  })

  it('CONTROL: exactly at the threshold it just runs', async () => {
    const c = ctx(CONFIRM_THRESHOLD)
    await runBulk(c, 'delete')
    expect(c.client.remove).toHaveBeenCalled()
    expect(c.confirmer.pending.value).toBeNull()
  })

  it('reports a failure and keeps the selection, so the operator can retry', async () => {
    const c = ctx(2)
    vi.mocked(c.client.remove).mockRejectedValueOnce(new Error('nope'))
    await runBulk(c, 'delete')
    expect(c.onError).toHaveBeenCalledWith('bulk delete failed: nope')
    expect(c.onDone).not.toHaveBeenCalled()
    expect(c.selection.count()).toBe(2)
  })

  it('reports a thrown non-Error too', async () => {
    const c = ctx(1)
    vi.mocked(c.client.retry).mockRejectedValueOnce('plain')
    await runBulk(c, 'retry')
    expect(c.onError).toHaveBeenCalledWith('bulk retry failed: plain')
  })
})
