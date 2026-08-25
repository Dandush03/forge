/**
 * Navigation for a zoomed window.
 *
 * One component with three consumers — the chart when it owns its zoom, a page driving it in
 * controlled mode, and the panel's metric sections. Two of those had no navigation at all before,
 * so a reader who zoomed in could only reset and start again.
 */
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import WindowControls from '../src/WindowControls.vue'

/** The control at a given position in a series it can move through. */
function controls(over: Record<string, unknown> = {}) {
  return mount(WindowControls, {
    props: { start: 10, furthest: 50, canEarlier: true, canLater: true, ...over },
  })
}

describe('WindowControls', () => {
  it('offers both steps, a scrubber and a reset', () => {
    const wrapper = controls()
    expect(wrapper.findAll('.charts-zoom-step')).toHaveLength(2)
    expect(wrapper.find('.charts-zoom-scrub').exists()).toBe(true)
    expect(wrapper.find('.charts-zoom-reset').exists()).toBe(true)
  })

  it('reports which way it was stepped', async () => {
    const wrapper = controls()
    await wrapper.findAll('.charts-zoom-step').at(0)!.trigger('click')
    await wrapper.findAll('.charts-zoom-step').at(1)!.trigger('click')
    expect(wrapper.emitted('pan')).toEqual([['earlier'], ['later']])
  })

  it('reports a scrub as the index to start at', async () => {
    const wrapper = controls()
    await wrapper.find('.charts-zoom-scrub').setValue('37')
    expect(wrapper.emitted('seek')).toEqual([[37]])
  })

  it('shows the scrubber where the window currently is', () => {
    const scrub = controls({ start: 22, furthest: 50 }).find('.charts-zoom-scrub')
    expect(scrub.attributes('value')).toBe('22')
    expect(scrub.attributes('max')).toBe('50')
  })

  it('disables a step with nowhere to go', () => {
    // The button's enabled state and its action have to agree, or pressing it does nothing.
    const wrapper = controls({ canEarlier: false, canLater: true })
    expect(wrapper.findAll('.charts-zoom-step').at(0)!.attributes('disabled')).toBeDefined()
    expect(wrapper.findAll('.charts-zoom-step').at(1)!.attributes('disabled')).toBeUndefined()
  })

  it('hides the scrubber when the window already spans everything', () => {
    expect(controls({ furthest: 0 }).find('.charts-zoom-scrub').exists()).toBe(false)
  })

  it('reports a reset', async () => {
    const wrapper = controls()
    await wrapper.find('.charts-zoom-reset').trigger('click')
    expect(wrapper.emitted('reset')).toHaveLength(1)
  })

  it('drops the reset for an owner that has its own way back', () => {
    // The gallery labels it "Show all"; two of them side by side would be a puzzle.
    expect(controls({ showReset: false }).find('.charts-zoom-reset').exists()).toBe(false)
  })

  it('names both steps for a screen reader', () => {
    const labels = controls()
      .findAll('.charts-zoom-step')
      .map((b) => b.attributes('aria-label'))
    expect(labels).toEqual(['Show the previous window', 'Show the next window'])
  })
})
