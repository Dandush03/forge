/**
 * What the panel's components share: the client they call, when to re-fetch, and
 * how to ask before something destructive.
 *
 * Ported from the Leptos panel's `provide_context` set — `IpcCtx`, `RefreshTick`,
 * `PollIntervalMs`, `Confirmer`. Vue's `provide`/`inject` with typed keys is the
 * same idea with the key spelled out, which is an improvement: the Rust version
 * panics at runtime through `expect_context` when a host forgets one.
 */
import type { InjectionKey, Ref } from 'vue'
import { inject, ref } from 'vue'

import type { QueueClient } from '../api/client'

/** The client every panel calls. Provided once by the host. */
export const QUEUE_CLIENT: InjectionKey<QueueClient> = Symbol('forge.queueClient')

/**
 * Bumped after any mutation, so every panel re-fetches at once rather than each
 * waiting out its own timer. Without it, retrying a job in the Dead tab leaves the
 * Overview's counts stale for up to five seconds.
 */
export const REFRESH_TICK: InjectionKey<Ref<number>> = Symbol('forge.refreshTick')

/**
 * How often live views re-fetch, in milliseconds. `0` is manual — mutations still
 * refresh through {@link REFRESH_TICK}.
 */
export const POLL_INTERVAL: InjectionKey<Ref<number>> = Symbol('forge.pollInterval')

/** Raises the confirmation modal. See {@link Confirmer}. */
export const CONFIRMER: InjectionKey<Confirmer> = Symbol('forge.confirmer')

/** A confirmation waiting on an answer. */
export interface ConfirmRequest {
  /** The prompt. Newlines are honoured. */
  readonly message: string
  /** The affirmative button's label — name the act, not "OK". */
  readonly confirmLabel: string
  /** Runs only if the operator agrees. */
  readonly onConfirm: () => void
}

/**
 * The handle a destructive action asks through.
 *
 * **Not `window.confirm`.** That returns `false` *silently* inside Tauri's
 * WKWebView — no dialog, no console line — so on the desktop build every guarded
 * action became a no-op that looked like a click that did nothing. Ordinary DOM
 * renders fine there; only the native modal primitives are blocked.
 */
export interface Confirmer {
  readonly pending: Ref<ConfirmRequest | null>
  ask(message: string, confirmLabel: string, onConfirm: () => void): void
}

/** A confirmer backed by a fresh ref. Provide one at the panel root. */
export function createConfirmer(): Confirmer {
  const pending = ref<ConfirmRequest | null>(null)
  return {
    pending,
    ask(message, confirmLabel, onConfirm) {
      pending.value = { message, confirmLabel, onConfirm }
    },
  }
}

/**
 * The client, or an explanation.
 *
 * Thrown rather than defaulted: a panel with no client renders empty tables and
 * looks like a queue with no work in it, which is the most misleading thing this
 * component could do.
 */
export function useQueueClient(): QueueClient {
  const client = inject(QUEUE_CLIENT, null)
  if (client === null) {
    throw new Error('no QueueClient provided — call provideQueuePanel() above the panel')
  }
  return client
}

/** The confirmer, or an explanation. See {@link useQueueClient}. */
export function useConfirmer(): Confirmer {
  const confirmer = inject(CONFIRMER, null)
  if (confirmer === null) {
    throw new Error('no Confirmer provided — call provideQueuePanel() above the panel')
  }
  return confirmer
}
