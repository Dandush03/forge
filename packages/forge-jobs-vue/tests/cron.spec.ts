/**
 * The cron row's wording.
 *
 * Relative labels are what the tab shows, because the runtime evaluates cron in
 * **UTC** — "in 5m" means the same thing wherever the operator sits, and an
 * absolute time alone would need a timezone caveat on every row.
 */
import { describe, expect, it } from 'vitest'

import { absoluteBoth, relativeLabel, shortDuration, toggleLabel } from '../src/panel/cron'

const NOW = Date.parse('2026-08-22T12:00:00Z')
const at = (secs: number) => new Date(NOW + secs * 1000).toISOString()

describe('shortDuration', () => {
  it('uses one unit, the largest that fits', () => {
    expect(shortDuration(30)).toBe('30s')
    expect(shortDuration(90)).toBe('1m')
    expect(shortDuration(7200)).toBe('2h')
    expect(shortDuration(3 * 86400)).toBe('3d')
  })
})

describe('relativeLabel', () => {
  it('is a dash when there is no timestamp', () => {
    expect(relativeLabel(null, 'ago', 'in', NOW)).toBe('—')
  })

  it('prefixes the future and suffixes the past', () => {
    expect(relativeLabel(at(300), 'ago', 'in', NOW)).toBe('in 5m')
    expect(relativeLabel(at(-300), 'ago', 'in', NOW)).toBe('5m ago')
  })

  it('says "just now" inside the dead band', () => {
    // A schedule firing at this instant should not flicker between "in 1s" and
    // "1s ago" every tick.
    expect(relativeLabel(at(2), 'ago', 'in', NOW)).toBe('just now')
    expect(relativeLabel(at(-2), 'ago', 'in', NOW)).toBe('just now')
  })

  it('CONTROL: just outside the band it commits to a direction', () => {
    expect(relativeLabel(at(6), 'ago', 'in', NOW)).toBe('in 6s')
  })
})

describe('absoluteBoth', () => {
  it('is a dash when there is no timestamp', () => {
    expect(absoluteBoth(null)).toBe('—')
  })

  it('gives the local time and the UTC one', () => {
    const label = absoluteBoth('2026-08-22T09:07:00Z')
    expect(label).toContain('(local)')
    expect(label).toContain('09:07 UTC')
  })
})

describe('toggleLabel', () => {
  it('names the act, and names it in progress', () => {
    expect(toggleLabel(true, false)).toBe('Pause')
    expect(toggleLabel(false, false)).toBe('Resume')
    expect(toggleLabel(true, true)).toBe('Pausing…')
    expect(toggleLabel(false, true)).toBe('Resuming…')
  })
})
