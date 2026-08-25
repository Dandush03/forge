/**
 * The icon set.
 *
 * Inline rather than a package: the brief asks for a modern outline family and, in the same breath,
 * for no giant icon dependencies. It also keeps the two ports honest — a Leptos consumer can copy a
 * `d` attribute, where it could not copy an npm package.
 */
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import ChartIcon from '../src/ChartIcon.vue'
import type { IconName } from '../src/ChartIcon.vue'

const NAMES: IconName[] = [
  'chevron-left',
  'chevron-right',
  'chevron-down',
  'expand',
  'close',
  'reset',
  'warning',
  'check',
  'empty',
]

describe('ChartIcon', () => {
  it('draws every name it declares', () => {
    // A name with no geometry renders an empty `<path>`, which is an invisible control.
    for (const name of NAMES) {
      const d = mount(ChartIcon, { props: { name } }).find('path').attributes('d')
      expect(d, name).toBeTruthy()
      expect(d!.length, name).toBeGreaterThan(4)
    }
  })

  it('gives each name its own geometry', () => {
    const paths = NAMES.map((name) => mount(ChartIcon, { props: { name } }).find('path').attributes('d'))
    expect(new Set(paths).size, 'two names sharing a path is a copy-paste slip').toBe(NAMES.length)
  })

  it('is one family: a 24-unit grid and a shared stroke', () => {
    for (const name of NAMES) {
      const svg = mount(ChartIcon, { props: { name } }).find('svg')
      expect(svg.attributes('viewBox'), name).toBe('0 0 24 24')
      expect(svg.attributes('stroke-width'), name).toBe('2')
      expect(svg.attributes('fill'), name).toBe('none')
    }
  })

  it('takes its colour from the text around it', () => {
    // So an icon in a disabled button dims with the button, without a rule per state.
    expect(mount(ChartIcon, { props: { name: 'close' } }).find('svg').attributes('stroke')).toBe(
      'currentColor',
    )
  })

  it('is hidden from assistive tech', () => {
    // Beside a label it is decoration; an icon-only control carries its own label on the button.
    const svg = mount(ChartIcon, { props: { name: 'close' } }).find('svg')
    expect(svg.attributes('aria-hidden')).toBe('true')
    expect(svg.attributes('focusable')).toBe('false')
  })

  it('sizes to 16 by default, and to whatever is asked', () => {
    expect(mount(ChartIcon, { props: { name: 'close' } }).find('svg').attributes('width')).toBe('16')
    const bigger = mount(ChartIcon, { props: { name: 'close', size: 20 } }).find('svg')
    expect(bigger.attributes('width')).toBe('20')
    expect(bigger.attributes('height')).toBe('20')
  })
})
