import { describe, expect, it } from 'vitest'
import { areaSeries } from '../src'

describe('areaSeries', () => {
  it('carries the name and the colour hook the stylesheet reads', () => {
    expect(areaSeries('done', 'green')).toEqual({
      name: 'done',
      colorClass: 'green',
      kind: 'area',
    })
  })
})
