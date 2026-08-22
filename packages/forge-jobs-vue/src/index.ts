/**
 * The Vue panel for the forge-jobs queue.
 *
 * The counterpart of the `forge-jobs-ui` Leptos crate: same API, same contract,
 * a different stack. A project picks the one that matches its front end, the way
 * it already picks `sqlite` or `postgres` for the backend.
 *
 * Today this exports the typed client. The components land on top of it.
 */
export * from './api/generated'
export * from './api/transport'
export * from './api/client'
