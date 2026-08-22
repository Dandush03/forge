/**
 * The transport, which is where the wire's awkward edges live.
 */
import { describe, expect, it, vi } from 'vitest'
import { httpTransport, QueueError, segment } from '../src'

/** A fetch that records its call and answers with this. */
function answering(status: number, body: string) {
  const calls: Array<{ url: string; init?: RequestInit }> = []
  const fetchImpl = vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url, init })
    return {
      ok: status >= 200 && status < 300,
      status,
      text: async () => body,
    } as Response
  })
  return { fetchImpl, calls }
}

describe('httpTransport', () => {
  it('joins the base and the path, and parses JSON', async () => {
    const { fetchImpl, calls } = answering(200, '{"ok":true}')
    const t = httpTransport('http://q.test/', fetchImpl)

    expect(await t.get('/queue/overview')).toEqual({ ok: true })
    expect(calls[0]?.url).toBe('http://q.test/queue/overview')
    expect(calls[0]?.init?.method).toBe('GET')
  })

  // **The routes that answer `()` send nothing.** Calling `.json()` on an empty
  // body throws, and an action that succeeded would be reported as failed —
  // which on a destructive route means somebody runs it twice.
  it('treats an empty body as success, not as a parse failure', async () => {
    const { fetchImpl } = answering(200, '')
    const t = httpTransport('http://q.test', fetchImpl)

    await expect(t.post('/queue/x/paused', { paused: true })).resolves.toBeUndefined()
  })

  it('sends a JSON body only when there is one', async () => {
    const { fetchImpl, calls } = answering(200, '1')
    const t = httpTransport('http://q.test', fetchImpl)

    await t.post('/jobs/retry-all-failed')
    await t.post('/jobs/retry', { ids: ['a'] })

    expect(calls[0]?.init?.body).toBeUndefined()
    expect(calls[1]?.init?.body).toBe('{"ids":["a"]}')
    expect((calls[1]?.init?.headers as Record<string, string>)['Content-Type']).toBe(
      'application/json',
    )
  })

  it('carries the status on a refusal so a caller can branch', async () => {
    const { fetchImpl } = answering(403, '')
    const t = httpTransport('http://q.test', fetchImpl)

    const refused = await t.get('/queue/overview').catch((e: unknown) => e)
    expect(refused).toBeInstanceOf(QueueError)
    expect((refused as QueueError).status).toBe(403)
    expect((refused as QueueError).message).toContain('/queue/overview')
  })

  // The host owns authentication: `forge_jobs_api::build` has none of its own.
  it('passes the host init through, so a session can be attached', async () => {
    const { fetchImpl, calls } = answering(200, '1')
    const t = httpTransport('http://q.test', fetchImpl, {
      credentials: 'include',
      headers: { Authorization: 'Bearer x' },
    })

    await t.get('/health')

    expect(calls[0]?.init?.credentials).toBe('include')
    expect((calls[0]?.init?.headers as Record<string, string>).Authorization).toBe('Bearer x')
  })

  it('builds a query string and omits what was left out', async () => {
    const { fetchImpl, calls } = answering(200, '[]')
    const t = httpTransport('http://q.test', fetchImpl)

    await t.get('/queue/timeline', { queue: 'mail', hours: 24, live: true, since: undefined })
    await t.get('/queue/workers', {})
    await t.get('/cron')

    expect(calls[0]?.url).toBe('http://q.test/queue/timeline?queue=mail&hours=24&live=true')
    expect(calls[1]?.url).toBe('http://q.test/queue/workers')
    expect(calls[2]?.url).toBe('http://q.test/cron')
  })

  it('omits a null as well as an undefined', async () => {
    const { fetchImpl, calls } = answering(200, '[]')
    const t = httpTransport('http://q.test', fetchImpl)

    await t.get('/jobs/failed', { queue: null })

    expect(calls[0]?.url).toBe('http://q.test/jobs/failed')
  })
})

describe('segment', () => {
  // A job id with a slash in it would otherwise address a different route.
  it('escapes a path segment', () => {
    expect(segment('a/b')).toBe('a%2Fb')
    expect(segment('a b')).toBe('a%20b')
  })
})
