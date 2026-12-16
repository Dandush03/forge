# @dandush03/jobs-vue

The Vue 3 port of `forge-jobs-ui` (all eight tabs), plus a typed client for every
route `forge-jobs-api` serves. The DTOs are generated from the Rust, so don't edit
`src/api/generated` by hand.

```ts
import { createQueueClient, httpTransport, provideQueuePanel, QueuePanel } from '@dandush03/jobs-vue'
import '@dandush03/jobs-vue/panel.css'
import '@dandush03/charts-vue/charts.css'

provideQueuePanel(app, createQueueClient(httpTransport('/api/jobs')))
// then render <QueuePanel /> wherever the panel should live
```

## What the server allows

`QueuePanel` reads `GET /capabilities` once and adapts to the answer:

- **`read_only`** — every mutating control is hidden, not just disabled, because
  the server has not mounted those routes. The header shows a `read-only` chip.
- **`payloads`** — `full`, `hidden`, or `partial` (with `payload_hidden_queues`).
  The drawer shows "Payload hidden by the server." for a hidden payload, and the
  payload search box is not offered where the server would refuse the search.
- **`config_owner`** — when a process rewrites the queue settings at startup,
  workers and backoff are shown as text with "set by {owner} at start".

Until the answer arrives, the panel **fails closed**: it is read-only with payloads
hidden. A server that predates the route answers 404, and `client.capabilities()`
treats that as `FULL_ACCESS`.

Each queue's `policy` changes what its numbers mean:

- `delete_on_success` — the card shows "deletes on delivery" and no done count.
- `never_dead` — the card shows "never dead", failed jobs are labelled
  "awaiting retry", attempts read `N` rather than `N/max`, and the retention
  settings are hidden.

The Retries and Dead tabs can be scoped to a single queue. A bulk retry or purge
across every queue first confirms, listing the queues it will touch.

## Several regions

`RegionSwitcher` places a region picker above the panel. Each region has its own
client. Switching region remounts the panel, so no state carries over from the
previous one:

```vue
<RegionSwitcher v-model="region" :regions="[
  { id: 'us-east', label: 'us-east', client: usEast },
  { id: 'eu-west', label: 'eu-west', client: euWest },
]" />
```

Any other attribute is passed through to `QueuePanel`. If `modelValue` names a
region that is not in the list, the switcher falls back to the first region.

## Developing

`pnpm preview` serves the gallery at <http://127.0.0.1:5180/forge/>. It runs the
panel over an in-memory queue. `#regions` shows two regions, one of them a
read-only relay: <http://127.0.0.1:5180/forge/?region=eu-west#regions>.
`pnpm test` runs Vitest, with 100% coverage required, and `pnpm e2e` runs Playwright.
