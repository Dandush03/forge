/**
 * The two stacks ship the same stylesheet and the same mark.
 *
 * `@dandush03/jobs-vue` cannot `include_str!` a Rust crate's files, so its copies are
 * copies — and a copy drifts. These are the gates that stop it: byte equality
 * against the Rust sources themselves, not against a snapshot of them.
 *
 * A rule that moved on one side only would be a panel that looks different
 * depending on which framework mounted it, which is the whole thing homologation
 * is for.
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import { FORGE_MARK_SVG } from '../src/panel/mark'

const here = (rel: string) => fileURLToPath(new URL(rel, import.meta.url))
const read = (rel: string) => readFileSync(here(rel), 'utf8')

describe('panel.css', () => {
  it('is byte-identical to the Rust crate’s copy', () => {
    expect(read('../src/panel/panel.css')).toBe(
      read('../../../crates/forge-jobs-ui/src/panel.css'),
    )
  })
})

describe('the Forge mark', () => {
  it('matches the Rust crate’s SVG', () => {
    // Trimmed on both sides: the constant is a JS string literal, and a trailing
    // newline in the file is not part of the markup either port renders.
    expect(FORGE_MARK_SVG.trim()).toBe(
      read('../../../crates/forge-jobs-ui/src/forge-mark.svg').trim(),
    )
  })

  it('inherits its colour from the surrounding text', () => {
    // The panel header sets no fill of its own; a hard-coded colour here is how the
    // mark ends up invisible on a dark host.
    expect(FORGE_MARK_SVG).toContain('currentColor')
  })
})
