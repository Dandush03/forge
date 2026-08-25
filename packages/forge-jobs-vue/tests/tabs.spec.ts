/**
 * Tab names as URL segments.
 *
 * The panel never touches the address bar — it has no idea whether it sits under a router, a hash,
 * or a Tauri window with no URL at all. These are what a host needs to build a route from a tab and
 * a tab from a route.
 */
import { describe, expect, it } from 'vitest'

import { TABS, isTabName, tabFromSlug, tabSlug } from '../src/panel/tabs'

describe('tabSlug', () => {
  it('is what a reader would expect to type', () => {
    expect(tabSlug('Queues')).toBe('queues')
    expect(tabSlug('DB health' as never)).toBe('db-health')
  })

  it('gives every tab its own segment', () => {
    const slugs = TABS.map(tabSlug)
    expect(new Set(slugs).size, 'two tabs sharing a URL is a routing bug').toBe(TABS.length)
  })
})

describe('tabFromSlug', () => {
  it('round-trips every tab', () => {
    for (const name of TABS) {
      expect(tabFromSlug(tabSlug(name)), name).toBe(name)
    }
  })

  it('does not care how a hand-typed URL was capitalised or spaced', () => {
    // Editing the address bar is the point of having paths.
    expect(tabFromSlug('QUEUES')).toBe('Queues')
    expect(tabFromSlug('  queues  ')).toBe('Queues')
    expect(tabFromSlug('/queues/')).toBe('Queues')
  })

  it('is null for a segment that names no tab', () => {
    // Not a default: whether an unknown segment is a redirect or a not-found is the host's call.
    expect(tabFromSlug('nonsense')).toBeNull()
    expect(tabFromSlug('')).toBeNull()
    expect(tabFromSlug(null)).toBeNull()
    expect(tabFromSlug(undefined)).toBeNull()
  })
})

describe('isTabName', () => {
  it('accepts the eight and nothing else', () => {
    for (const name of TABS) {
      expect(isTabName(name)).toBe(true)
    }
    expect(isTabName('queues'), 'a slug is not a name').toBe(false)
    expect(isTabName(null)).toBe(false)
  })
})
