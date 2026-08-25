/**
 * The focus trap, checked directly.
 *
 * Every branch here is a case the two overlays can reach but cannot easily be
 * driven into from a mounted component — an empty dialog, a previously-focused
 * element that is not an HTML one, a wanted control that is not rendered. Testing
 * the helpers where they live is what keeps those from being written and never
 * exercised, which is how the trap came to be absent in the first place.
 */
import { afterEach, describe, expect, it } from 'vitest'

import { focusFirst, focusables, restoreFocus, trapTab } from '../src/panel/focus'

/** A dialog with `n` buttons in it, attached so focus is real. */
function dialog(inner: string): HTMLElement {
  const root = document.createElement('div')
  root.tabIndex = -1
  root.innerHTML = inner
  document.body.append(root)
  return root
}

const tab = (over: Partial<KeyboardEventInit> = {}) =>
  new KeyboardEvent('keydown', { key: 'Tab', cancelable: true, ...over })

afterEach(() => {
  document.body.innerHTML = ''
})

describe('focusables', () => {
  it('lists the tab stops in document order', () => {
    const root = dialog('<button id="a"></button><a id="b" href="#x"></a><input id="c">')
    expect(focusables(root).map((node) => node.id)).toEqual(['a', 'b', 'c'])
  })

  it('skips what a keyboard cannot reach', () => {
    // The dialog's own `tabindex="-1"` is the reason for that clause: it is
    // focusable on purpose and must not become a stop on the way round.
    const root = dialog('<button disabled></button><input disabled><div tabindex="-1"></div>')
    expect(focusables(root)).toEqual([])
  })
})

describe('trapTab', () => {
  it('wraps forward off the last stop', () => {
    const root = dialog('<button id="a"></button><button id="b"></button>')
    const last = root.querySelector<HTMLElement>('#b')!
    last.focus()
    const event = tab()
    trapTab(root, event)
    expect(document.activeElement?.id).toBe('a')
    expect(event.defaultPrevented).toBe(true)
  })

  it('wraps backward off the first stop', () => {
    const root = dialog('<button id="a"></button><button id="b"></button>')
    root.querySelector<HTMLElement>('#a')!.focus()
    const event = tab({ shiftKey: true })
    trapTab(root, event)
    expect(document.activeElement?.id).toBe('b')
    expect(event.defaultPrevented).toBe(true)
  })

  it('leaves the browser to move focus anywhere but the ends', () => {
    const root = dialog('<button id="a"></button><button id="b"></button><button id="c"></button>')
    root.querySelector<HTMLElement>('#b')!.focus()
    for (const shiftKey of [false, true]) {
      const event = tab({ shiftKey })
      trapTab(root, event)
      expect(document.activeElement?.id).toBe('b')
      expect(event.defaultPrevented).toBe(false)
    }
  })

  it('holds focus on a dialog with nothing in it yet', () => {
    // The drawer between opening and its first response: real, and the one case
    // where "wrap to the first stop" has no answer.
    const root = dialog('')
    const event = tab()
    trapTab(root, event)
    expect(document.activeElement).toBe(root)
    expect(event.defaultPrevented).toBe(true)
  })
})

describe('focusFirst', () => {
  it('starts on the named control', () => {
    const root = dialog('<button id="a"></button><button id="b" class="wanted"></button>')
    focusFirst(root, '.wanted')
    expect(document.activeElement?.id).toBe('b')
  })

  it('starts on the dialog when it names none', () => {
    const root = dialog('<button id="a"></button>')
    focusFirst(root)
    expect(document.activeElement).toBe(root)
  })

  it('falls back to the dialog when the named control is not rendered', () => {
    const root = dialog('<button id="a"></button>')
    focusFirst(root, '.absent')
    expect(document.activeElement).toBe(root)
  })
})

describe('restoreFocus', () => {
  it('returns focus to the control that opened the overlay', () => {
    const opener = document.createElement('button')
    document.body.append(opener)
    restoreFocus(opener)
    expect(document.activeElement).toBe(opener)
  })

  it('does nothing when nothing held focus', () => {
    expect(() => restoreFocus(null)).not.toThrow()
  })

  it('leaves an element that is not an HTML one alone', () => {
    // `document.activeElement` is typed `Element`, and an `<svg>` can hold focus.
    // Calling `focus()` blind would throw on the close path, which is the worst
    // possible moment: the modal would stay up.
    const anchor = document.createElement('button')
    document.body.append(anchor)
    anchor.focus()
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
    document.body.append(svg)
    expect(() => restoreFocus(svg)).not.toThrow()
    expect(document.activeElement).toBe(anchor)
  })
})
