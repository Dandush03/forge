/**
 * The two stacks ship the same stylesheet.
 *
 * `@dandush03/charts-vue` cannot `include_str!` a Rust crate's file, so its copy is a
 * copy — and a copy drifts. This is the gate that stops it: byte equality, checked
 * against the Rust source itself rather than against a snapshot of it.
 *
 * A rule that moved on one side only would be a chart that draws differently
 * depending on which framework mounted it, which is the whole thing homologation
 * is for.
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const here = (rel: string) => fileURLToPath(new URL(rel, import.meta.url))

describe('charts.css', () => {
  it('is byte-identical to the Rust crate’s copy', () => {
    const rust = readFileSync(here('../../../crates/forge-charts/src/charts.css'), 'utf8')
    const vue = readFileSync(here('../src/charts.css'), 'utf8')
    expect(vue).toBe(rust)
  })
})
