/**
 * Which period a section is looking at.
 */
import { describe, expect, it } from 'vitest'

import { PRESETS, useTimeWindow } from '../src/panel/useTimeWindow'
import { DEFAULT_PRESET_IDX } from '../src/panel/timeline'

describe('useTimeWindow', () => {
  it('starts on the default preset', () => {
    const period = useTimeWindow()
    expect(period.activePreset.value).toBe(DEFAULT_PRESET_IDX)
    expect(period.pinned.value).toBe(false)
  })

  it('resolves a concrete period to fetch', () => {
    const asked = useTimeWindow().resolve()
    const span = (Date.parse(asked.to) - Date.parse(asked.from)) / 1000
    expect(span).toBe(PRESETS[DEFAULT_PRESET_IDX]!.secs)
    expect(asked.bucketSecs).toBeGreaterThan(0)
  })

  it('resolves against the clock at call time, not at construction', async () => {
    // A rolling preset ends at the moment of the request; resolving once would hand the fetcher a
    // window that is already stale.
    const period = useTimeWindow()
    const first = period.resolve()
    await new Promise((r) => setTimeout(r, 5))
    expect(period.resolve().to).not.toBe(first.to)
  })

  it('picks another period', () => {
    const period = useTimeWindow()
    period.pick(0)
    expect(period.activePreset.value).toBe(0)
    // One call: each reads the clock.
    const { from, to } = period.resolve()
    const span = (Date.parse(to) - Date.parse(from)) / 1000
    expect(span).toBe(PRESETS[0]!.secs)
  })

  it('reports a pinned window as no preset, and resets out of it', () => {
    const period = useTimeWindow()
    period.spec.value = { kind: 'pinned', from: 'a', to: 'b', bucketSecs: 5 }
    expect(period.activePreset.value).toBeNull()
    expect(period.pinned.value).toBe(true)

    period.reset()
    expect(period.activePreset.value).toBe(DEFAULT_PRESET_IDX)
    expect(period.pinned.value).toBe(false)
  })

  it('can start somewhere other than the default', () => {
    expect(useTimeWindow(0).activePreset.value).toBe(0)
  })
})
