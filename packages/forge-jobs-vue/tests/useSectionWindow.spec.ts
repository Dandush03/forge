/**
 * A section's window, and the navigation for it.
 *
 * Tested directly because the three sections that use it render the controls only while a window is
 * pinned — so the no-window paths are unreachable through their markup, and asserting them here is
 * the only honest way to know they hold.
 */
import { describe, expect, it, vi } from 'vitest'

import { useSectionWindow } from '../src/panel/useSectionWindow'

/** A window over `total` buckets, with a spy on the markers it drops. */
function section(total = 20) {
  const onChange = vi.fn()
  return { s: useSectionWindow(() => total, onChange), onChange }
}

describe('useSectionWindow', () => {
  it('starts on the whole period', () => {
    const { s } = section()
    expect(s.window.value).toBeNull()
    expect(s.slice([1, 2, 3])).toEqual([1, 2, 3])
    expect(s.at.value).toEqual({ start: 0, furthest: 0 })
    expect(s.canPan.value).toEqual({ earlier: false, later: false })
  })

  it('pins a window from a drag and drops the markers', () => {
    const { s, onChange } = section()
    s.zoom(4, 12)
    expect(s.window.value).toEqual({ from: 4, to: 12 })
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(s.slice(Array.from({ length: 20 }, (_, i) => i))).toEqual([4, 5, 6, 7, 8, 9, 10, 11, 12])
  })

  it('reports where it sits and how far it could', () => {
    const { s } = section()
    s.zoom(4, 12)
    // Nine wide over twenty buckets, so the furthest start is eleven.
    expect(s.at.value).toEqual({ start: 4, furthest: 11 })
  })

  it('steps, and says which way it can', () => {
    const { s } = section()
    s.zoom(0, 4)
    expect(s.canPan.value).toEqual({ earlier: false, later: true })
    s.pan('later')
    expect(s.window.value!.from).toBeGreaterThan(0)
    s.pan('earlier')
    expect(s.window.value).toEqual({ from: 0, to: 4 })
  })

  it('seeks to a chosen start', () => {
    const { s } = section()
    s.zoom(0, 4)
    s.seek(10)
    expect(s.window.value).toEqual({ from: 10, to: 14 })
  })

  it('drops the markers whenever the window moves', () => {
    const { s, onChange } = section()
    s.zoom(0, 4)
    s.pan('later')
    s.seek(2)
    s.reset()
    // An index means a different instant after every one of those.
    expect(onChange).toHaveBeenCalledTimes(4)
  })

  it('resets to the whole period', () => {
    const { s } = section()
    s.zoom(4, 12)
    s.reset()
    expect(s.window.value).toBeNull()
  })

  it('ignores a step with nowhere to go', () => {
    const { s } = section()
    s.zoom(0, 4)
    s.pan('earlier')
    expect(s.window.value, 'already hard against the start').toEqual({ from: 0, to: 4 })
  })

  it('ignores a move while nothing is pinned', () => {
    // Unreachable through the sections' markup — the controls are not rendered — so this is the
    // only place it can be asserted at all.
    const { s, onChange } = section()
    s.pan('later')
    s.seek(5)
    expect(s.window.value).toBeNull()
    expect(onChange).not.toHaveBeenCalled()
  })

  it('copes with a window wider than what came back', () => {
    // A poll can return fewer buckets than the window was pinned against.
    const { s } = section(3)
    s.zoom(0, 9)
    expect(s.at.value.furthest).toBe(0)
    expect(s.slice([1, 2, 3])).toEqual([1, 2, 3])
  })
})
