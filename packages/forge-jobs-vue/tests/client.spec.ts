/**
 * The client's routing: does each method reach the path the Rust serves.
 *
 * A recording transport rather than a fetch double — the point here is the
 * mapping from method to route, not the HTTP, which `transport.spec.ts` covers.
 */
import { describe, expect, it } from 'vitest'
import { createQueueClient } from '../src'
import type { QueryParams, QueueTransport } from '../src'

function recording() {
  const seen: Array<{ verb: string; path: string; arg?: unknown }> = []
  const transport: QueueTransport = {
    get: async <T,>(path: string, query?: QueryParams) => {
      seen.push({ verb: 'GET', path, arg: query })
      return undefined as T
    },
    post: async <T,>(path: string, body?: unknown) => {
      seen.push({ verb: 'POST', path, arg: body })
      return undefined as T
    },
  }
  return { transport, seen }
}

describe('the client routes', () => {
  it('reads go to their documented paths', async () => {
    const { transport, seen } = recording()
    const q = createQueueClient(transport)

    await q.health()
    await q.storageInfo()
    await q.queueOverview()
    await q.workers()
    await q.cron()

    expect(seen.map((c) => `${c.verb} ${c.path}`)).toEqual([
      'GET /health',
      'GET /storage/info',
      'GET /queue/overview',
      'GET /queue/workers',
      'GET /cron',
    ])
  })

  it('passes a query through untouched', async () => {
    const { transport, seen } = recording()
    await createQueueClient(transport).timeline({ queue: 'mail' } as never)
    expect(seen[0]?.arg).toEqual({ queue: 'mail' })
  })

  it('sends a filter as a body, because it is one', async () => {
    const { transport, seen } = recording()
    await createQueueClient(transport).jobs({ status: 'dead' } as never)
    expect(seen[0]).toMatchObject({ verb: 'POST', path: '/jobs/list', arg: { status: 'dead' } })
  })

  // A job id can contain anything; unescaped it would address a different route.
  it('escapes an id into the path', async () => {
    const { transport, seen } = recording()
    const q = createQueueClient(transport)

    await q.inspect('a/b')
    await q.runNow('a b')
    await q.triggerCron('nightly/reap')

    expect(seen.map((c) => c.path)).toEqual([
      '/jobs/inspect/a%2Fb',
      '/jobs/run-now/a%20b',
      '/cron/nightly%2Freap/trigger',
    ])
  })

  it('puts a queue name in the path and its setting in the body', async () => {
    const { transport, seen } = recording()
    const q = createQueueClient(transport)

    await q.setPaused('mail', { paused: true } as never)
    await q.setMaxWorkers('mail', { max_workers: 4 } as never)
    await q.setBackoff('mail', { enabled: true } as never)
    await q.setRetention('mail', { done_days: 7 } as never)
    await q.setCronEnabled('nightly', { enabled: false } as never)
    await q.setCronExpr('nightly', { expr: '0 4 * * *' } as never)
    await q.setCronDedupe('nightly', { seconds: 60 } as never)

    expect(seen.map((c) => c.path)).toEqual([
      '/queue/mail/paused',
      '/queue/mail/max-workers',
      '/queue/mail/backoff',
      '/queue/mail/retention',
      '/cron/nightly/enabled',
      '/cron/nightly/expr',
      '/cron/nightly/dedupe',
    ])
  })

  it('reaches every destructive route it claims to', async () => {
    const { transport, seen } = recording()
    const q = createQueueClient(transport)

    await q.remove({ ids: [] } as never)
    await q.removeByStatus({ status: 'dead' } as never)
    await q.removeDoneOlderThan({ days: 30 } as never)
    await q.cleanup()

    expect(seen.map((c) => c.path)).toEqual([
      '/jobs/delete',
      '/jobs/delete-by-status',
      '/jobs/delete-done-older-than',
      '/queue/cleanup',
    ])
  })

  it('covers the remaining reads and actions', async () => {
    const { transport, seen } = recording()
    const q = createQueueClient(transport)

    await q.processes({ queue: 'mail' } as never)
    await q.metricSeries({ metric: 'x' } as never)
    await q.resourceSeries({ hours: 1 } as never)
    await q.dbSeries({ hours: 1 } as never)
    await q.failed({ queue: 'mail' })
    await q.kinds({})
    await q.scheduled({ queue: 'mail' } as never)
    await q.enqueue({ kind: 'x' } as never)
    await q.enqueueDemo({ queue: 'mail' } as never)
    await q.retry({ ids: [] } as never)
    await q.retryAllFailed()
    await q.retryAllByStatus({ status: 'failed' } as never)
    await q.requeue({ ids: [] } as never)

    expect(seen.map((c) => c.path)).toEqual([
      '/queue/processes',
      '/queue/metric-series',
      '/queue/resource-series',
      '/queue/db-series',
      '/jobs/failed',
      '/jobs/kinds',
      '/jobs/scheduled',
      '/jobs/enqueue',
      '/jobs/enqueue-demo',
      '/jobs/retry',
      '/jobs/retry-all-failed',
      '/jobs/retry-all-by-status',
      '/jobs/requeue',
    ])
  })
})
