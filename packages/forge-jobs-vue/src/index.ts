/**
 * The Vue panel for the forge-jobs queue.
 *
 * The counterpart of the `forge-jobs-ui` Leptos crate: same API, same contract, a
 * different stack. A project picks the one that matches its front end, the way it
 * already picks `sqlite` or `postgres` for the backend.
 *
 * ```ts
 * import { createQueueClient, httpTransport, provideQueuePanel, QueuePanel } from '@dandush03/jobs-vue'
 * import '@dandush03/jobs-vue/panel.css'
 * import '@dandush03/charts-vue/charts.css'
 *
 * provideQueuePanel(app, createQueueClient(httpTransport('/api/jobs')))
 * ```
 */
export * from './api/generated'
export * from './api/transport'
export * from './api/client'
export * from './panel'
