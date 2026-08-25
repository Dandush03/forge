# browser-test

Drive the Vue components in a real browser. Apply when adding or changing anything
in `packages/forge-charts-vue` or `packages/forge-jobs-vue` that a pointer, a
stylesheet, or a layout can affect — and whenever a change is described as "it
looks wrong" rather than "it computes the wrong number".

## Why this suite exists separately from vitest

The unit suite runs under `happy-dom`, which reports **every element as a
zero-sized box**. So `getBoundingClientRect()` has to be stubbed, and every
assertion about hit-testing, crosshair placement, or tooltip flipping is really an
assertion about a box nobody laid out. Those tests are still worth having — they
cover the arithmetic — but they cannot fail for the reasons a user notices.

This suite can. It is the only place where real layout, real CSS, and real pointer
hit-testing are checked, and the only place a missing stylesheet is visible at all
(a page with no CSS still renders every path, and looks broken).

## Running it

```sh
pnpm exec playwright test                  # builds the gallery, serves it, drives it
pnpm exec playwright test -g "zoom"        # one test
pnpm exec playwright test --headed         # watch it happen
pnpm exec playwright show-trace test-results/<dir>/trace.zip
```

`webServer` in `playwright.config.ts` **builds** before serving, so a run cannot
pass against a stale `dist/`. First run on a new machine needs
`pnpm exec playwright install chromium`.

## Writing one

- **The gallery is the fixture.** Every case is a section in
  `packages/preview/src/App.vue` with a `data-testid`. If a behaviour has no
  section, add one — a test that cannot be looked at by a human is half a test.
- **The Jobs panel runs on a fake queue.** `packages/preview/src/queue.ts` is an
  in-memory `QueueClient` whose mutations really change what the next read returns,
  so a purge that claims to have deleted rows must leave a table showing fewer. Add
  state there rather than stubbing a route in the test.
- **Scope locators to a section.** The gallery holds the chart demos *and* the
  panel, which is itself full of charts. A page-wide `.charts-plot-area` nth-index
  will silently start pointing at the wrong one the next time a section is added.
- **Hang tests on `data-testid`, not on library class names.** `.charts-crosshair`
  is a styling hook; renaming it is a style change, and a suite that breaks on it
  will get its selectors loosened until it asserts nothing.
- **`mouse.move` does not auto-scroll.** `boundingBox()` is viewport-relative, so a
  chart below the fold gets "hovered" at coordinates outside the window and nothing
  happens — silently, with no error. Call `scrollIntoViewIfNeeded()` first. The
  `hover` / `drag` helpers in `e2e/chart.spec.ts` already do.
- **No retries.** `retries: 0` is deliberate: a retried flake is a bug that stays
  hidden. If a test is flaky, find out why or delete it — do not paper over it.
- **Assert the thing a person would notice.** "The fill resolves to a `url(...)`
  gradient" catches a missing stylesheet; "a path element exists" does not.

## Adding data

`packages/preview/src/data.ts` seeds a small LCG rather than calling
`Math.random`. Keep it that way: a test asserting a tooltip's contents must assert
the same number tomorrow.
