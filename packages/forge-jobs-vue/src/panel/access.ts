/**
 * What the server lets the panel do and show, and what each queue's policy changes
 * about its numbers.
 *
 * Ported from the Leptos panel's capability context. `QueuePanel` fetches
 * `GET /capabilities` once and provides it here together with the queue overview,
 * so a card, a table row or the drawer can ask "may I offer this button?" and
 * "what does this count mean on this queue?" without fetching anything itself.
 *
 * **Hidden, not greyed out.** A read-only server does not mount its mutating
 * routes, so a disabled Delete button would be a promise the server cannot keep.
 */
import type { ComputedRef, InjectionKey, Ref } from 'vue'
import { computed, inject, ref } from 'vue'

import { FULL_ACCESS } from '../api/client'
import type { CapabilitiesDto, JobRowDto, QueueOverviewDto, QueuePolicyDto } from '../api/generated'

/** What `QueuePanel` shares with every tab. */
export interface PanelState {
  /**
   * The server's capabilities, or `null` until they are known. Until then the
   * panel is read-only with payloads hidden: failing closed for a moment is
   * better than flashing a Delete button at a server that refuses it.
   */
  readonly capabilities: Readonly<Ref<CapabilitiesDto | null>>
  /** The latest queue overview, for policies, names and counts. */
  readonly queues: Readonly<Ref<readonly QueueOverviewDto[]>>
}

/** Provided by `QueuePanel`. A component mounted on its own gets full access. */
export const PANEL_STATE: InjectionKey<PanelState> = Symbol('forge.panelState')

/** The policy of a queue the overview does not list (yet): the default one. */
export const DEFAULT_POLICY: QueuePolicyDto = Object.freeze({
  delete_on_success: false,
  never_dead: false,
})

/** What a component reads from {@link PANEL_STATE}. */
export interface Access {
  readonly caps: ComputedRef<CapabilitiesDto | null>
  readonly queues: Readonly<Ref<readonly QueueOverviewDto[]>>
  /** No mutating route is mounted — or the capabilities are not known yet. */
  readonly readOnly: ComputedRef<boolean>
  /** Who rewrites the queues' settings at its start, if anyone. */
  readonly configOwner: ComputedRef<string | null>
  /** The policy of `queue`. */
  policy(queue: string): QueuePolicyDto
}

/** The panel's state, or full access for a component mounted without `QueuePanel`. */
export function useAccess(): Access {
  const state = inject(PANEL_STATE, null) ?? {
    capabilities: ref<CapabilitiesDto | null>(FULL_ACCESS),
    queues: ref<readonly QueueOverviewDto[]>([]),
  }
  const caps = computed(() => state.capabilities.value)
  return {
    caps,
    queues: state.queues,
    readOnly: computed(() => caps.value?.read_only ?? true),
    configOwner: computed(() => caps.value?.config_owner ?? null),
    policy: (queue) => policyOf(state.queues.value, queue),
  }
}

/** `queue`'s policy in `queues`, or the default. */
export function policyOf(queues: readonly QueueOverviewDto[], queue: string): QueuePolicyDto {
  return queues.find((q) => q.name === queue)?.policy ?? DEFAULT_POLICY
}

/**
 * Whether a filter on `queue` (`''` = every queue) can never match a `done` row:
 * the queue deletes its jobs on success, or every queue listed does. The Jobs tab
 * does not offer a Done tab that would always be empty. No queues known: offer it.
 */
export function doneNeverKept(queues: readonly QueueOverviewDto[], queue: string): boolean {
  if (queue === '') {
    return queues.length > 0 && queues.every((q) => (q.policy ?? DEFAULT_POLICY).delete_on_success)
  }
  return policyOf(queues, queue).delete_on_success
}

/** Whether `queue`'s payloads are withheld (`null` capabilities: not known yet, so yes). */
export function payloadHidden(caps: CapabilitiesDto | null, queue: string): boolean {
  if (caps === null) {
    return true
  }
  switch (caps.payloads) {
    case 'full':
      return false
    case 'partial':
      return caps.payload_hidden_queues.includes(queue)
    default:
      return true
  }
}

/**
 * Whether the payload search box is offered for a filter on `queue` (`''` = every
 * queue). A search over hidden payloads is a content oracle, so the server refuses
 * it, and the panel does not offer what the server refuses.
 */
export function searchHidden(caps: CapabilitiesDto | null, queue: string): boolean {
  if (caps === null || caps.payloads === 'hidden') {
    return true
  }
  if (caps.payloads === 'full') {
    return false
  }
  return queue === '' ? caps.payload_hidden_queues.length > 0 : caps.payload_hidden_queues.includes(queue)
}

/**
 * A row's attempts. `N/max` normally; just `N` on a never-dead queue, where
 * `max_attempts` is ignored and "37/5" would read as a bug.
 */
export function attemptsLabel(row: Pick<JobRowDto, 'attempts' | 'max_attempts'>, policy: QueuePolicyDto): string {
  return policy.never_dead ? String(row.attempts) : `${row.attempts}/${row.max_attempts}`
}

/** The badges a queue card shows for its policy. */
export function policyBadges(policy: QueuePolicyDto): string[] {
  return [
    ...(policy.delete_on_success ? ['deletes on delivery'] : []),
    ...(policy.never_dead ? ['never dead'] : []),
  ]
}
