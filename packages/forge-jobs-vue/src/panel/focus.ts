/**
 * What a `role="dialog"` owes a keyboard.
 *
 * Two overlays here — the confirmation modal and the job drawer — are dialogs in
 * every sense except that the browser is not managing them, and a div with the
 * role on it gets none of `<dialog>`'s behaviour for free. Tab walks straight out
 * of it and into the page behind, Escape does nothing, and the control that
 * opened it never gets focus back, so an operator who closes the drawer with the
 * keyboard lands at the top of the document instead of on the row they were
 * reading.
 *
 * It lives in one module rather than in each component because both need all of
 * it, and a focus trap written twice is a focus trap that gets fixed once.
 */
import type { ComputedRef, Ref } from 'vue'
import { nextTick, onBeforeUnmount, watch } from 'vue'

/**
 * What Tab can land on.
 *
 * `[tabindex="-1"]` is excluded on purpose: that is what marks the dialog
 * container itself, which is focusable deliberately — it is where focus starts —
 * but is not a stop on the way round.
 */
const TAB_STOPS = [
  'button:not([disabled])',
  'a[href]',
  'input:not([disabled])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(', ')

/** Every tab stop inside `root`, in document order. */
export function focusables(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(TAB_STOPS))
}

/**
 * Keep Tab inside `root`, wrapping at both ends.
 *
 * Only the two ends are handled; every other stop is the browser's own business,
 * and intercepting those would mean reimplementing tab order for no gain.
 */
export function trapTab(root: HTMLElement, event: KeyboardEvent): void {
  const items = focusables(root)
  if (items.length === 0) {
    // A drawer still fetching its job has nothing to land on yet. Focus stays on
    // the dialog rather than escaping to whatever is behind it.
    event.preventDefault()
    root.focus()
    return
  }
  const first = items[0]!
  const last = items.at(-1)!
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault()
    first.focus()
  }
}

/**
 * Put focus where the dialog wants it to start.
 *
 * Falls back to the dialog itself, which is both the safe answer when the wanted
 * control is not rendered yet and the right one when a dialog names no preference:
 * a screen reader then reads the dialog's own label before anything inside it.
 */
export function focusFirst(root: HTMLElement, selector?: string): void {
  const wanted = selector === undefined ? null : root.querySelector<HTMLElement>(selector)
  ;(wanted ?? root).focus()
}

/**
 * Give focus back to whatever held it before the overlay opened.
 *
 * `Element`, not `HTMLElement`: that is how wide `document.activeElement` is
 * typed, and an `<svg>` genuinely can hold focus. Only an HTML element is
 * guaranteed to carry `focus()`, so anything else is left alone rather than
 * throwing on the close path — where the throw would leave the modal up.
 */
export function restoreFocus(previous: Element | null): void {
  if (previous instanceof HTMLElement) {
    previous.focus()
  }
}

/** What {@link useOverlay} needs from the component that owns the dialog. */
export interface OverlayOptions {
  /** Whether the dialog is on screen. */
  readonly open: Ref<boolean> | ComputedRef<boolean>
  /** The dialog element — the one carrying `role="dialog"` and `tabindex="-1"`. */
  readonly root: Ref<HTMLElement | null>
  /** Escape asks for this. What closing means is the component's own business. */
  readonly close: () => void
  /** Selector, inside the dialog, for the control focus should start on. */
  readonly initial?: string
}

/**
 * Wire a dialog element up to the keyboard for as long as it is on screen.
 *
 * `overlay-open` goes on `<html>` rather than on anything this library renders,
 * because the scroll it has to lock is the *host's* — a drawer that pins its own
 * overflow still leaves the page behind it scrolling under the operator's finger.
 * `panel.css` carries the rule, so a host that ships the stylesheet gets the lock
 * without knowing the class exists.
 */
export function useOverlay(options: OverlayOptions): void {
  let previous: Element | null = null
  let detach: (() => void) | null = null

  function teardown(): void {
    document.documentElement.classList.remove('overlay-open')
    detach?.()
    detach = null
  }

  watch(
    options.open,
    async (open) => {
      if (!open) {
        teardown()
        restoreFocus(previous)
        previous = null
        return
      }
      previous = document.activeElement
      document.documentElement.classList.add('overlay-open')
      await nextTick()
      // Rendered by now: the same flag drives the `v-if` that creates it.
      const root = options.root.value!
      detach = listen(root, options.close)
      focusFirst(root, options.initial)
    },
    { immediate: true },
  )

  // A panel unmounted while its drawer is open would otherwise leave the host
  // scroll-locked, with a keydown listener still holding the removed element.
  onBeforeUnmount(teardown)
}

/**
 * Escape and Tab, heard on `document` for as long as the returned function is
 * uncalled.
 *
 * On `document` rather than on the dialog: the scrim is a sibling of it, not a
 * child, and a key pressed while focus has drifted anywhere else still has to be
 * heard — which is the case the trap exists to correct.
 *
 * Binding the listener's lifetime to the open dialog is also what lets the
 * handler below assume one: it cannot run when there is nothing to trap.
 */
function listen(root: HTMLElement, close: () => void): () => void {
  const onKeydown = (event: KeyboardEvent): void => {
    if (event.key === 'Escape') {
      event.preventDefault()
      close()
      return
    }
    if (event.key !== 'Tab') {
      return
    }
    trapTab(root, event)
  }
  document.addEventListener('keydown', onKeydown)
  return () => document.removeEventListener('keydown', onKeydown)
}
