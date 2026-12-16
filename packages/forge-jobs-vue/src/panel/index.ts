/**
 * The Vue Jobs panel.
 *
 * The counterpart of the `forge-jobs-ui` Leptos crate: same eight tabs, same class
 * names, same stylesheet. A host provides a {@link QueueClient} and mounts
 * {@link QueuePanel}; everything else is internal.
 */
import type { App } from 'vue'
import { ref } from 'vue'

import type { QueueClient } from '../api/client'
import { CONFIRMER, POLL_INTERVAL, QUEUE_CLIENT, REFRESH_TICK, createConfirmer } from './context'

export { default as QueuePanel } from './QueuePanel.vue'
export { default as RegionSwitcher } from './RegionSwitcher.vue'
export type { QueueRegion } from './RegionSwitcher.vue'
export {
  DEFAULT_POLICY,
  PANEL_STATE,
  attemptsLabel,
  payloadHidden,
  policyBadges,
  searchHidden,
} from './access'
export type { PanelState } from './access'
export { TABS, isTabName, tabFromSlug, tabSlug } from './tabs'
export type { TabName } from './tabs'
export { QUEUE_CLIENT, CONFIRMER, POLL_INTERVAL, REFRESH_TICK, createConfirmer } from './context'
export type { Confirmer, ConfirmRequest } from './context'
export { usePoll } from './usePoll'
export type { Poll, PollOptions } from './usePoll'
export {
  BUCKET_SECS,
  absoluteMinute,
  agoLabel,
  bucketLabel,
  firesIn,
  formatBucketSize,
  formatBytes,
  formatCount,
  formatMs,
  formatPercent,
  pickBucketSecs,
  secondsSince,
} from './format'
export { FORGE_MARK_SVG } from './mark'

/**
 * Wire the panel into an app.
 *
 * A single call rather than four `provide`s, because three of the four are
 * plumbing a host has no opinion about — and a panel missing one of them throws
 * rather than rendering a queue that looks empty.
 *
 * Call it on the app (`provideQueuePanel(app, client)`), or from a parent
 * component's `setup` by passing no app.
 */
export function provideQueuePanel(app: App, client: QueueClient): void {
  app.provide(QUEUE_CLIENT, client)
  app.provide(CONFIRMER, createConfirmer())
  app.provide(POLL_INTERVAL, ref(2000))
  app.provide(REFRESH_TICK, ref(0))
}
