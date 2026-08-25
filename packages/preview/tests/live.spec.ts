/**
 * Which queue the gallery drives.
 *
 * The gallery is otherwise covered by Playwright, because mounting components in a real
 * browser is where its behaviour is observable. This is the exception: the choice between
 * a real server and the fake is a pure function of one env var, and getting it wrong is
 * silent — a gallery that claims to be live while driving a fixture proves nothing, and
 * looks identical.
 */
import { describe, expect, it } from 'vitest'

import { galleryQueue, jobsApiBase } from '../src/live'

describe('jobsApiBase', () => {
  it('is empty when nothing names an API', () => {
    expect(jobsApiBase({})).toBe('')
  })

  it('reads the configured base', () => {
    expect(jobsApiBase({ VITE_JOBS_API: '/jobs-api' })).toBe('/jobs-api')
  })

  it('treats whitespace as absence', () => {
    // `VITE_JOBS_API=` in a shell arrives as an empty string, and `= ` as a space. Neither
    // is an address, and both would otherwise build a client pointed at the page itself.
    expect(jobsApiBase({ VITE_JOBS_API: '   ' })).toBe('')
  })

  it('ignores a value that is not a string', () => {
    expect(jobsApiBase({ VITE_JOBS_API: 3 })).toBe('')
  })

  it('lets the query string choose, so one bundle serves both modes', () => {
    expect(jobsApiBase({}, '?api=/api/jobs')).toBe('/api/jobs')
  })

  it('the query string wins over the build-time value', () => {
    // The build default has to stay the fake — a gallery that needs a backend is one nobody
    // opens — so the URL is what escalates, not the other way round.
    expect(jobsApiBase({ VITE_JOBS_API: '/jobs-api' }, '?api=/api/jobs')).toBe('/api/jobs')
  })

  it('an empty api parameter is not an address', () => {
    // `?api=` is how somebody clears it by hand. Read as a base it would point at the page.
    expect(jobsApiBase({}, '?api=')).toBe('')
  })

  it('CONTROL: an unrelated query parameter changes nothing', () => {
    expect(jobsApiBase({ VITE_JOBS_API: '/jobs-api' }, '?tab=cron')).toBe('/jobs-api')
  })
})

describe('galleryQueue', () => {
  it('falls back to the fake, and says it is not live', () => {
    const { client, live } = galleryQueue({})
    expect(live).toBe(false)
    expect(typeof client.queueOverview).toBe('function')
  })

  it('builds an HTTP client when an API is named, and says it is live', () => {
    const { client, live } = galleryQueue({ VITE_JOBS_API: '/jobs-api' })
    expect(live).toBe(true)
    expect(typeof client.queueOverview).toBe('function')
  })

  it('asks the named base, not the page', async () => {
    // The distinction the `live` flag claims: a real client must actually go out over the
    // wire, to the address it was given.
    //
    // The stub is installed *before* `galleryQueue`, because `httpTransport` captures its
    // fetch when it is constructed rather than when it sends. Installed after, the client
    // holds happy-dom's real fetch and the test tries to resolve a hostname.
    const seen: string[] = []
    /* eslint-disable @typescript-eslint/no-explicit-any -- swapping a global for one call */
    const original = (globalThis as any).fetch
    ;(globalThis as any).fetch = (url: string) => {
      seen.push(url)
      return Promise.resolve(new Response('[]', { status: 200 }))
    }
    try {
      await galleryQueue({ VITE_JOBS_API: 'http://queue.test/base' }).client.queueOverview()
    } finally {
      ;(globalThis as any).fetch = original
    }
    /* eslint-enable @typescript-eslint/no-explicit-any */
    expect(seen).toEqual(['http://queue.test/base/queue/overview'])
  })

  it('CONTROL: the fake goes nowhere near the network', async () => {
    /* eslint-disable @typescript-eslint/no-explicit-any -- swapping a global for one call */
    const original = (globalThis as any).fetch
    let called = false
    ;(globalThis as any).fetch = () => {
      called = true
      return Promise.reject(new Error('the fake must not fetch'))
    }
    try {
      await galleryQueue({}).client.queueOverview()
    } finally {
      ;(globalThis as any).fetch = original
    }
    /* eslint-enable @typescript-eslint/no-explicit-any */
    expect(called).toBe(false)
  })
})
