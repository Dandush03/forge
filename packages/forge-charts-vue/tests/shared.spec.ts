/**
 * The shared index.
 *
 * The template-unwrap trap this helper exists for is a Vue behaviour, not ours, and
 * a unit test with `h()` does not reproduce it — the unwrapping happens in compiled
 * templates. The gallery's browser test proves it instead: two charts in real SFC
 * markup, one crosshair, hovering either moves both.
 */
import { describe, expect, it } from 'vitest'
import { isReactive } from 'vue'

import { sharedIndex } from '../src/shared'

describe('sharedIndex', () => {
  it('starts at nothing hovered', () => {
    expect(sharedIndex().value).toBeNull()
  })

  it('is reactive, so a chart redraws when a sibling writes it', () => {
    expect(isReactive(sharedIndex())).toBe(true)
  })
})
