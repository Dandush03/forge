/**
 * The tooltip card.
 *
 * It exists because `charts.css` shipped the styling for one and no component to build it, so
 * every consumer hand-rolled a worse version — the gallery's own demos ended up showing a bare
 * timestamp, and one showing a number with nothing saying what the number was.
 */
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import ChartTooltip from '../src/ChartTooltip.vue'

const ROWS = [
  { label: 'Completed', value: '90', colorClass: '1' },
  { label: 'Failed', value: '3', colorClass: '2' },
]

/** The card over `rows`. */
function card(rows: typeof ROWS | { label: string; value: string }[] = ROWS) {
  return mount(ChartTooltip, { props: { title: '00:24', rows } })
}

describe('ChartTooltip', () => {
  it('names the point and every series on it', () => {
    const wrapper = card()
    expect(wrapper.find('.charts-tooltip-date').text()).toBe('00:24')
    expect(wrapper.findAll('.charts-tooltip-label').map((l) => l.text())).toEqual([
      'Completed',
      'Failed',
    ])
    expect(wrapper.findAll('.charts-tooltip-value').map((v) => v.text())).toEqual(['90', '3'])
  })

  it('gives each dot its series’ own slot, so it matches the line it names', () => {
    const dots = card().findAll('.charts-tooltip-dot')
    expect(dots.at(0)!.classes()).toContain('charts-series-1')
    expect(dots.at(1)!.classes()).toContain('charts-series-2')
  })

  it('draws no dot for a row that names no series', () => {
    // A total, or anything else that is not one of the plotted series.
    const wrapper = card([{ label: 'Total', value: '93' }])
    expect(wrapper.findAll('.charts-tooltip-dot')).toHaveLength(0)
    expect(wrapper.find('.charts-tooltip-label').text()).toBe('Total')
  })

  it('renders a heading and nothing else when there are no rows', () => {
    // A hover past the end of the data still has an instant to name.
    const wrapper = card([])
    expect(wrapper.find('.charts-tooltip-date').text()).toBe('00:24')
    expect(wrapper.findAll('.charts-tooltip-row')).toHaveLength(0)
  })
})
