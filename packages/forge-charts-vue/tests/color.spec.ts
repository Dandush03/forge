/**
 * The legend's colour overrides.
 *
 * Two of these are security tests, not formatting tests: the picked value is
 * interpolated into an inline `style="…"`, so anything that is not a colour is a
 * CSS-injection payload, and a synthetic `input` event carries whatever its sender
 * chose.
 */
import { describe, expect, it } from 'vitest'

import { isHexColor, rootStyle, softenHex } from '../src/color'

describe('isHexColor', () => {
  it('accepts what a native colour input emits', () => {
    expect(isHexColor('#4262ff')).toBe(true)
    expect(isHexColor('4262ff')).toBe(true)
    expect(isHexColor('#abc')).toBe(true)
    expect(isHexColor('  #ABC  ')).toBe(true)
  })

  it('rejects a wrong-length hex', () => {
    expect(isHexColor('#4262f')).toBe(false)
    expect(isHexColor('')).toBe(false)
  })

  it('rejects anything that is not hex', () => {
    expect(isHexColor('#zzzzzz')).toBe(false)
    expect(isHexColor('red')).toBe(false)
  })

  it('rejects a CSS-injection payload', () => {
    expect(isHexColor('red; background: url(http://evil/)')).toBe(false)
  })
})

describe('softenHex', () => {
  it('drops a long hex to 45% alpha', () => {
    expect(softenHex('#4262ff')).toBe('rgba(66, 98, 255, 0.45)')
    expect(softenHex('4262ff')).toBe('rgba(66, 98, 255, 0.45)')
  })

  it('expands a short hex first', () => {
    expect(softenHex('#abc')).toBe('rgba(170, 187, 204, 0.45)')
  })

  it('passes anything unparseable straight through', () => {
    expect(softenHex('rebeccapurple')).toBe('rebeccapurple')
    expect(softenHex('#zzzzzz')).toBe('#zzzzzz')
  })
})

describe('rootStyle', () => {
  it('always carries the height variable', () => {
    expect(rootStyle(320, new Map())).toBe('--charts-height: 320px;')
  })

  it('emits both the solid and the soft variable for an override', () => {
    expect(rootStyle(320, new Map([['a', '#4262ff']]))).toBe(
      '--charts-height: 320px; --charts-series-a: #4262ff; --charts-series-a-soft: rgba(66, 98, 255, 0.45);',
    )
  })

  it('drops a non-colour that reached the map anyway', () => {
    // CONTROL for the write-side gate: the read path must refuse it too, so a bug
    // that bypasses the picker cannot land CSS in the style attribute.
    expect(rootStyle(320, new Map([['a', 'red; background: url(http://evil/)']]))).toBe(
      '--charts-height: 320px;',
    )
  })
})
