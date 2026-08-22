/**
 * Every route the Rust router serves has a method on the client.
 *
 * **This is the homologation.** Two panels now speak to one API — the Leptos one
 * and this — and nothing in either language checks that a panel knows about a
 * route the server grew last week. A missing method is not a compile error; it is
 * a feature quietly absent from one UI and present in the other.
 *
 * So the router is read and compared. A new route fails this until somebody binds
 * it, and the exception list has exactly one entry with a reason attached.
 */
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

/**
 * Routes the client deliberately does not bind.
 *
 * `/metrics` answers Prometheus text exposition, not JSON. It is for a scraper,
 * and a panel that rendered it would be rendering a different product.
 */
const NOT_FOR_A_PANEL = ['/metrics']

const ROUTER = resolve(process.cwd(), 'crates/forge-jobs-api/src/router.rs')
const CLIENT = resolve(process.cwd(), 'packages/forge-jobs-vue/src/api/client.ts')

/** Every path passed to `.route(` in the Rust router. */
function routed(): string[] {
  const rust = readFileSync(ROUTER, 'utf8')
  const build = rust.slice(rust.indexOf('pub fn build'))
  return [...build.matchAll(/\.route\(\s*"([^"]+)"/g)].map((m) => m[1] as string)
}

/** The path each client method calls, with `${segment(x)}` normalised back to `{param}`. */
function bound(): string[] {
  const ts = readFileSync(CLIENT, 'utf8')
  const impl = ts.slice(ts.indexOf('export function createQueueClient'))
  return [...impl.matchAll(/transport\.(?:get|post)[<(]?[^(]*\(\s*[`']([^`']+)[`']/g)]
    .map((m) => (m[1] as string).replace(/\$\{segment\([a-z]+\)\}/g, 'X'))
}

describe('the client covers the router', () => {
  // The control: two empty lists compare equal and prove nothing.
  it('finds the routes and the bindings', () => {
    expect(routed().length).toBeGreaterThanOrEqual(35)
    expect(bound().length).toBeGreaterThanOrEqual(34)
  })

  it('binds every route a panel is meant to call', () => {
    const isBound = new Set(bound().map(normalise))
    const missing = routed()
      .filter((path) => !NOT_FOR_A_PANEL.includes(path))
      .filter((path) => !isBound.has(normalise(path)))

    expect(missing, `unbound routes: ${missing.join(', ')}`).toEqual([])
  })

  it('binds nothing the router does not serve', () => {
    const served = new Set(routed().map(normalise))
    const stray = bound()
      .map(normalise)
      .filter((path) => !served.has(path))

    expect(stray, `bound but not served: ${stray.join(', ')}`).toEqual([])
  })

  it('excludes only what it can justify', () => {
    expect(NOT_FOR_A_PANEL).toEqual(['/metrics'])
  })
})

/** `/jobs/inspect/{id}` and `/jobs/inspect/X` are the same route. */
function normalise(path: string): string {
  return path.replace(/\{[a-z_]+\}/g, 'X')
}
