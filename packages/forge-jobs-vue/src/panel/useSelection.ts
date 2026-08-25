/**
 * Which rows are ticked, and what a bulk action does with them.
 *
 * Ported from `forge-jobs-ui::bulk_actions`. The confirmation above
 * {@link CONFIRM_THRESHOLD} rows was a `window.prompt` in an earlier version of the
 * Rust, which the Tauri webview silently declines to show — so the action just
 * dropped. It goes through the in-DOM modal here for the same reason.
 */
import { ref } from 'vue'
import type { Ref } from 'vue'

import type { QueueClient } from '../api/client'
import type { Confirmer } from './context'
import type { BulkAction } from './jobs'
import { bulkPrompt, bulkVerb } from './jobs'

/** The ticked set, and the ways it changes. */
export interface Selection {
  readonly ids: Ref<Set<string>>
  toggle(id: string): void
  setAll(ids: Iterable<string>): void
  clear(): void
  readonly count: () => number
}

/** A fresh, empty selection. */
export function useSelection(): Selection {
  const ids = ref(new Set<string>())
  return {
    ids,
    toggle(id) {
      const next = new Set(ids.value)
      if (!next.delete(id)) {
        next.add(id)
      }
      ids.value = next
    },
    setAll(next) {
      ids.value = new Set(next)
    },
    clear() {
      ids.value = new Set()
    },
    count: () => ids.value.size,
  }
}

/** What a bulk run needs to do its work. */
export interface BulkContext {
  readonly client: QueueClient
  readonly confirmer: Confirmer
  readonly selection: Selection
  /** Called after the action lands, so the panel re-fetches. */
  readonly onDone: () => void
  /** Called when it does not, so the failure is visible rather than logged. */
  readonly onError: (message: string) => void
}

/**
 * Run a bulk action over the current selection.
 *
 * A selection that has already been cleared is a no-op rather than a request that
 * deletes nothing — the double-click case.
 */
export async function runBulk(ctx: BulkContext, action: BulkAction): Promise<void> {
  const ids = [...ctx.selection.ids.value]
  if (ids.length === 0) {
    return
  }
  const warning = bulkPrompt(action, ids.length)
  if (warning !== null) {
    ctx.confirmer.ask(warning, bulkVerb(action), () => void execute(ctx, action, ids))
    return
  }
  await execute(ctx, action, ids)
}

/** Send it. */
async function execute(ctx: BulkContext, action: BulkAction, ids: string[]): Promise<void> {
  const call = {
    retry: () => ctx.client.retry({ ids }),
    requeue: () => ctx.client.requeue({ ids }),
    delete: () => ctx.client.remove({ ids }),
  }[action]
  try {
    await call()
  } catch (cause) {
    ctx.onError(
      `bulk ${bulkVerb(action).toLowerCase()} failed: ${cause instanceof Error ? cause.message : String(cause)}`,
    )
    return
  }
  ctx.selection.clear()
  ctx.onDone()
}
