/**
 * Which queue the gallery drives: a real server, or the in-memory fake.
 *
 * The fake exists so the gallery works with nothing running, and it is the right
 * default — but it is also a hand-written imitation of forge's behaviour, so a panel
 * that looks correct against it has proved very little. Pointed at a running
 * `jobs-server` the same components exercise the real router, the real DTOs and the
 * real Postgres storage, which is the only way to find the mismatch between what the
 * panel expects and what forge actually sends.
 *
 * Chosen by `VITE_JOBS_API`, a build-time value rather than a runtime one because Vite
 * inlines it — there is no server here to read an environment from.
 *
 *     VITE_JOBS_API=/jobs-api pnpm --filter @dandush03/preview build
 *
 * A relative value is the useful one: served through agendia's dev server, `/jobs-api`
 * resolves against the console's own origin, which is what its proxy is listening on.
 * An absolute URL works too and needs the server to allow the origin.
 */
import type { QueueClient } from '@dandush03/jobs-vue'
import { createQueueClient, httpTransport } from '@dandush03/jobs-vue'

import { fakeQueue } from './queue'

/**
 * Where the queue API is, or `''` for none — the fake.
 *
 * The query string wins over the build-time value, so one bundle serves both: `/forge/` is the fake
 * and `/forge/?api=/api/jobs` drives a real server. That matters because the default has to keep
 * working with nothing running — a gallery that needs a backend is a gallery nobody opens — while
 * the interesting case is one URL away instead of one rebuild away.
 */
export function jobsApiBase(env: Record<string, unknown>, search = ''): string {
  const asked = new URLSearchParams(search).get('api')
  const raw = asked ?? env['VITE_JOBS_API']
  return typeof raw === 'string' ? raw.trim() : ''
}

/**
 * The client the gallery runs on.
 *
 * `credentials: 'same-origin'` because the realistic deployment puts this behind the
 * host's session — agendia's console proxies it from an origin the operator is already
 * signed in to, and a fetch that drops the cookie would 401 against the real mount even
 * though the unauthenticated dev server lets it through.
 */
export function galleryQueue(
  env: Record<string, unknown>,
  search = '',
): { client: QueueClient; live: boolean; base: string } {
  const base = jobsApiBase(env, search)
  return base === ''
    ? { client: fakeQueue(), live: false, base }
    : {
        client: createQueueClient(httpTransport(base, fetch, { credentials: 'same-origin' })),
        live: true,
        base,
      }
}
