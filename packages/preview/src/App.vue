<script setup lang="ts">
/**
 * The gallery.
 *
 * Every section is one claim about the component, and every claim is something a
 * browser test can check. The `data-testid` attributes exist for that test — the
 * class names all belong to the library and are the wrong thing to hang a test on,
 * because renaming one is a styling change, not a contract change.
 */
import {
  AreaChart,
  ChartTooltip,
  TimeRange,
  WindowControls,
  areaSeries,
  panZoom,
  seekZoom,
  sharedIndex,
} from '@dandush03/charts-vue'
import { QueuePanel, RegionSwitcher, bucketLabel, tabFromSlug, tabSlug } from '@dandush03/jobs-vue'
import type { QueueRegion, TabName } from '@dandush03/jobs-vue'
import { computed, inject, ref, watch } from 'vue'

import type { Point } from './data'
import { bucketFor, series } from './data'
import { fakeQueue } from './queue'

/**
 * Two in-memory regions for the switcher: an ordinary queue server, and one that
 * imitates a `forge-relay` management mount (read-only, payloads hidden, relay
 * policies). Each is its own world, as two regions' databases are.
 *
 * `?region=eu-west` opens on the relay, so a link (or a screenshot) can land there.
 */
const regionsNow = Date.now()
const REGIONS: QueueRegion[] = [
  { id: 'us-east', label: 'us-east', client: fakeQueue(regionsNow) },
  { id: 'eu-west', label: 'eu-west · relay', client: fakeQueue(regionsNow, { relay: true }) },
]
const region = ref(new URLSearchParams(location.search).get('region') ?? 'us-east')

/**
 * Slots, not invented names.
 *
 * `areaSeries(name, colorClass)` takes a CSS-class fragment, and the library ships eight numbered
 * slots. These demos used `'a'` and `'b'` — names nothing had a token for — so every area fell
 * through to the default and drew a black silhouette. Assign in order; the order is the validated
 * separation guarantee.
 */
const SERIES = [areaSeries('Completed', '1'), areaSeries('Failed', '2')]

/**
 * Which panel tab is open, kept in the address bar as a path.
 *
 * `/forge/queues`, not `/forge#Queues`. A path is what a reader expects to be able to type, edit
 * and share; a capitalised fragment is an implementation detail leaking into the URL.
 *
 * The panel reports the tab and takes one back — what that means is the host's business. Here it is
 * the path, so a refresh, a bookmark or a pasted link all land on the same tab. A real console would
 * bind this to its router instead; the panel cannot tell the difference.
 */
const tab = ref<TabName>(tabFromPath())

/** Where the gallery is mounted, so the tab segment is appended rather than replacing it. */
const BASE = '/forge/'

/** The tab the current path names, or the default. A stale link must not open an empty panel. */
function tabFromPath(): TabName {
  return tabFromSlug(decodeURIComponent(location.pathname.slice(BASE.length))) ?? 'Overview'
}

watch(tab, (name) => {
  // `replaceState`, not `pushState`: switching tabs should not fill the back button with them.
  history.replaceState(null, '', `${BASE}${tabSlug(name)}${location.search}`)
})

// Back and forward still work, because the path is the source of truth.
globalThis.addEventListener('popstate', () => {
  tab.value = tabFromPath()
})

/**
 * The periods on offer, and the data for the one that is showing.
 *
 * A period *refetches* here rather than slicing: asking for seven days used to redraw the same
 * sixty minutes, which made the control look broken. This is what a real host does, so it is what
 * the demo should do.
 */
/**
 * Whether the panel is driving a real server, from `main.ts`.
 *
 * Injected rather than read from `import.meta.env` here, so one place decides — and the
 * `false` default means a gallery mounted without the provide claims the weaker thing,
 * never the stronger one.
 */
const live = inject<boolean>('gallery-live', false)
const apiBase = inject<string>('gallery-api', '')

const PERIODS = [
  { label: '5m', secs: 5 * 60 },
  { label: '30m', secs: 30 * 60 },
  { label: '1h', secs: 60 * 60 },
  { label: '12h', secs: 12 * 60 * 60 },
  { label: '1D', secs: 24 * 60 * 60 },
  { label: '7D', secs: 7 * 24 * 60 * 60 },
]

/** Which period is showing. An hour to start — recent enough to read, long enough to have shape. */
const period = ref(2)

const span = computed(() => PERIODS[period.value]?.secs ?? 3600)

/** The series for the chosen period. Regenerated when it changes, as a fetch would be. */
const all = computed<Point[]>(() => series(span.value))

/** Labelled at the precision the period's buckets deserve — minutes for an hour, days for a week. */
function labelAt(index: number): string {
  const point = all.value[index]
  return point === undefined ? '' : bucketLabel(point.at, bucketFor(span.value), span.value)
}

const xLabel = (p: Point) => bucketLabel(p.at, bucketFor(span.value), span.value)
const yValues = (p: Point) => [p.done, p.failed]
// One value each for the paired charts below. A shared `yValues` returning both, against one
// declared series, plots the *first* value on both — two charts that look synced because they are
// drawing the same line.
const doneOnly = (p: Point) => [p.done]
const failedOnly = (p: Point) => [p.failed]

/**
 * Every series at the hovered point, labelled.
 *
 * One shared builder rather than a different hand-rolled snippet per demo: these were showing a
 * bare timestamp, or `00:24 · 90` with nothing saying what 90 was. A tooltip that names the time
 * and not the numbers is the one thing a tooltip exists to do.
 */
function rowsAt(index: number) {
  const point = all.value[index]
  if (point === undefined) {
    return []
  }
  return [
    { label: 'Completed', value: String(point.done), colorClass: '1' },
    { label: 'Failed', value: String(point.failed), colorClass: '2' },
  ]
}

/**
 * The shared hover and pin the paired charts below both read.
 *
 * `sharedIndex()` rather than `ref()`: a top-level ref is unwrapped on its way
 * through the template, and each chart would get its own copy of the number.
 */
const crosshair = sharedIndex()
const pinned = sharedIndex()

/** The controlled chart's own window, which it slices itself on the callback. */
const zoomWindow = ref<{ from: number; to: number } | null>(null)
const windowed = computed(() =>
  zoomWindow.value === null
    ? all.value
    : all.value.slice(zoomWindow.value.from, zoomWindow.value.to + 1),
)
const offset = computed(() => zoomWindow.value?.from ?? 0)

function zoomed(from: number, to: number): void {
  zoomWindow.value = { from, to }
}

function clearWindow(): void {
  zoomWindow.value = null
}

/**
 * Move the window without changing its width.
 *
 * In controlled mode the chart has no window of its own, so it offers no controls — the page owns
 * the range and therefore has to own the stepping too. `panZoom` is exported for exactly this: the
 * arithmetic is the same one the chart uses on itself.
 */
function step(direction: 'earlier' | 'later'): void {
  if (zoomWindow.value === null) {
    return
  }
  const moved = panZoom(
    { fromIndex: zoomWindow.value.from, toIndex: zoomWindow.value.to },
    all.value.length,
    direction,
  )
  if (moved !== null) {
    zoomWindow.value = { from: moved.fromIndex, to: moved.toIndex }
  }
}

/** Jump the window to a chosen start — the same helper the chart uses on itself. */
function seek(fromIndex: number): void {
  if (zoomWindow.value === null) {
    return
  }
  const moved = seekZoom(
    { fromIndex: zoomWindow.value.from, toIndex: zoomWindow.value.to },
    all.value.length,
    fromIndex,
  )
  zoomWindow.value = { from: moved.fromIndex, to: moved.toIndex }
}

/** How far along the window sits, and how far it could. */
const windowAt = computed(() => {
  if (zoomWindow.value === null) {
    return { start: 0, furthest: 0 }
  }
  const width = zoomWindow.value.to - zoomWindow.value.from + 1
  return { start: zoomWindow.value.from, furthest: Math.max(all.value.length - width, 0) }
})

/** Whether there is anywhere to step, so a dead button can say so. */
const canStep = computed(() => ({
  earlier:
    zoomWindow.value !== null &&
    panZoom({ fromIndex: zoomWindow.value.from, toIndex: zoomWindow.value.to }, all.value.length, 'earlier') !==
      null,
  later:
    zoomWindow.value !== null &&
    panZoom({ fromIndex: zoomWindow.value.from, toIndex: zoomWindow.value.to }, all.value.length, 'later') !==
      null,
}))
</script>

<template>
  <main class="gallery">
    <header>
      <!--
        The way out.

        This gallery is normally reached from another app's dev server proxying `/forge` — agendia's
        console does — and the tab lands on `/forge/queues` with no navigation of its own. Without
        this, a reader who opened it directly, or followed a link into a deep tab, has only the
        browser's back button, and a fresh tab has no history to go back through.

        `/` is deliberately absolute: it means "whatever is hosting this gallery", which is the
        console when proxied. Standalone on the preview server it lands on that server's root, which
        is this same gallery — harmless, and the honest answer to "there is no console here".
      -->
      <a class="home" href="/">← Back to the console</a>
      <h1>forge — Vue components</h1>
      <p>
        The Vue ports of <code>forge-charts</code> and <code>forge-jobs-ui</code> — the same
        components forge ships for Leptos, drawing the same picture from the same numbers. The jobs
        panel below names the queue it is driving; every chart on this page is generated data.
      </p>
    </header>

    <section data-testid="panel">
      <h2>Jobs panel</h2>
      <!--
        Which queue this is has to be on the page.

        The fake and the real server render the same components, so there is no way to tell
        them apart by looking — and "the panel works" means one thing when it is driving
        forge's own router over HTTP and something much weaker when it is driving a fixture
        written to make the panel look right.
      -->
      <p v-if="live" class="live">
        <strong>Live.</strong> Driving <code>forge-jobs-api</code> over HTTP at
        <code>{{ apiBase }}</code> — real router, real DTOs, real Postgres. An empty queue here
        means an empty queue there.
      </p>
      <p v-else class="fake">
        <strong>In-memory fake.</strong> No server. Append
        <code>?api=/api/jobs</code> to this URL to drive agendia's own mounted queue instead —
        it needs an owner session, because that API is gated.
      </p>
      <p>
        The whole of <code>@dandush03/jobs-vue</code>. Every tab does something: filter the table,
        purge a status, pause a queue, edit a cron expression.
      </p>
      <QueuePanel v-model:tab="tab" />
    </section>

    <section id="regions" data-testid="regions">
      <h2>Regions</h2>
      <p>
        One panel per server, switched in place. Each region is its own queue database, so
        picking one <em>remounts</em> the panel against that region's client rather than mixing
        two servers' numbers. <strong>eu-west</strong> imitates a <code>forge-relay</code>
        management mount: read-only, payloads hidden, every queue deleting on delivery and never
        going dead.
      </p>
      <RegionSwitcher v-model="region" :regions="REGIONS" />
    </section>

    <section data-testid="basic">
      <h2>Area chart</h2>
      <p>
        An hour of throughput. Hover anywhere to read the exact numbers for that minute. Drag
        sideways across the chart to zoom into a stretch — a <strong>Reset zoom</strong> button
        appears while you are zoomed in and puts the whole hour back.
      </p>
      <TimeRange
        :presets="PERIODS"
        :active="period"
        :pinned="false"
        @pick="period = $event"
        @reset="period = PERIODS.length - 1"
      />
      <AreaChart
        :data="all"
        :x-label="xLabel"
        :y-values="yValues"
        :series="SERIES"
        :height="320"
      >
        <template #tooltip="{ index }">
          <ChartTooltip data-testid="tip" :title="labelAt(index)" :rows="rowsAt(index)" />
        </template>
      </AreaChart>
    </section>

    <section data-testid="synced">
      <h2>Two charts, one crosshair</h2>
      <p>
        Two charts kept in step. Move the pointer over either one and <em>both</em> mark the same
        instant, so a spike in one can be read against the other. Click to leave the marker there:
        it stays after the pointer moves away, which is what lets you look at one chart and then
        the other. Escape — or a click on the page behind them — removes it.
      </p>
      <TimeRange
        :presets="PERIODS"
        :active="period"
        :pinned="false"
        @pick="period = $event"
        @reset="period = PERIODS.length - 1"
      />
      <p data-testid="pinned-readout">pinned: {{ pinned.value ?? 'none' }}</p>
      <AreaChart
        :data="all"
        :x-label="xLabel"
        :y-values="doneOnly"
        :series="[SERIES[0]!]"
        :height="180"
        :legend="false"
        :crosshair="crosshair"
        :pinned="pinned"
        :y-format="(v: number) => `${v}/m`"
      >
        <template #tooltip="{ index }">
          <ChartTooltip data-testid="tip-top" :title="labelAt(index)" :rows="rowsAt(index)" />
        </template>
      </AreaChart>
      <AreaChart
        :data="all"
        :x-label="xLabel"
        :y-values="failedOnly"
        :series="[SERIES[1]!]"
        :height="180"
        :legend="false"
        :crosshair="crosshair"
        :pinned="pinned"
      >
        <template #tooltip="{ index }">
          <ChartTooltip data-testid="tip-bottom" :title="labelAt(index)" :rows="rowsAt(index)" />
        </template>
      </AreaChart>
    </section>

    <section data-testid="controlled">
      <h2>Controlled zoom</h2>
      <p>
        The same drag, but this chart does not zoom itself. It reports the range you selected and
        lets the page decide what to draw — which is how a real dashboard fetches just that stretch
        instead of hiding rows it already downloaded. The range in effect is shown below; press
        <strong>Show all</strong> to widen it again.
      </p>
      <TimeRange
        :presets="PERIODS"
        :active="period"
        :pinned="false"
        @pick="period = $event"
        @reset="period = PERIODS.length - 1"
      />
      <p data-testid="window-readout">
        window: {{ zoomWindow ? `${zoomWindow.from}–${zoomWindow.to}` : 'full' }}
      </p>
      <!-- Disabled when there is nowhere to go: a control that does nothing when you press it is
           indistinguishable from a broken one. -->
      <!-- The same control the chart shows itself when it owns the zoom. Here the page owns it,
           so the page renders it — and gets stepping and scrubbing for free. -->
      <WindowControls
        v-if="zoomWindow !== null"
        data-testid="window-controls"
        :start="windowAt.start"
        :furthest="windowAt.furthest"
        :can-earlier="canStep.earlier"
        :can-later="canStep.later"
        :show-reset="false"
        @pan="step"
        @seek="seek"
      />
      <button
        data-testid="clear-window"
        type="button"
        :disabled="zoomWindow === null"
        :title="
          zoomWindow === null
            ? 'Already showing the whole range — drag across the plot to narrow it first'
            : 'Widen back to the whole range'
        "
        @click="clearWindow"
      >
        Show all
      </button>
      <AreaChart
        :data="windowed"
        :x-label="xLabel"
        :y-values="yValues"
        :series="SERIES"
        :height="240"
        :on-zoom="zoomed"
      >
        <!-- The index is in the *windowed* data, so it is offset back into the full series. -->
        <template #tooltip="{ index }">
          <ChartTooltip
            data-testid="tip-controlled"
            :title="labelAt(offset + index)"
            :rows="rowsAt(offset + index)"
          />
        </template>
      </AreaChart>
    </section>

    <section data-testid="empty">
      <h2>No data</h2>
      <p>
        What an empty chart says. A bare pair of axes reads as a chart that failed to draw, so it
        says the window is empty instead.
      </p>
      <AreaChart :data="[]" :x-label="xLabel" :y-values="yValues" :series="SERIES" :height="140" />
    </section>
  </main>
</template>

<style>
body {
  margin: 0;
  background: #f6f7fb;
  color: #111827;
  font: 15px/1.5 system-ui, -apple-system, 'Segoe UI', sans-serif;
}

.gallery {
  max-width: 960px;
  margin: 0 auto;
  padding: 32px 24px 96px;
}

.gallery h1 {
  font-size: 24px;
  margin: 0 0 4px;
}

.gallery h2 {
  font-size: 17px;
  margin: 0 0 4px;
}

.gallery header p,
.gallery section > p {
  margin: 0 0 12px;
  color: #4b5563;
}

/* `>`, not a descendant selector.
 *
 * The panel's own markup is built from <section> elements — the timeline, each metric card, the
 * job table. A descendant selector dressed every one of them as a gallery card, so a *collapsed*
 * metric panel became a tall empty box that read as a chart which had failed to render. The
 * gallery's job is to show these components, not to restyle them. */
.gallery > section {
  background: #fff;
  border: 1px solid #e5e7eb;
  border-radius: 12px;
  padding: 20px;
  margin-top: 24px;
}

/* #9ca3af measured 2.54:1 — a button too faint to read as the word it is. 5.12:1 instead. */
.gallery > section > button:disabled {
  color: #4b5563;
  cursor: not-allowed;
  opacity: 0.85;
}
.live,
.fake {
  border-left: 3px solid;
  border-radius: 0 4px 4px 0;
  font-size: 13px;
  padding: 6px 10px;
}
.live {
  background: #e3f4e9;
  border-color: #0a5c3e;
  color: #0a5c3e;
}
.fake {
  background: #f6eae1;
  border-color: #8a5300;
  color: #8a5300;
}
.home {
  color: #17518f;
  display: inline-block;
  font-size: 13px;
  margin-bottom: 8px;
  text-decoration: none;
}
.home:hover {
  text-decoration: underline;
}
.gallery code {
  background: #eef2ff;
  border-radius: 4px;
  padding: 1px 5px;
}

/* `> section >`, not a descendant selector — the same mistake as `.gallery section` was.
 *
 * The panel is full of buttons with their own design: a primary action, destructive ones, subtle
 * icon toggles. A descendant rule here repainted every one of them as the same white pill, so the
 * panel's own variants vanished — and `margin-bottom` pushed each button up relative to whatever it
 * shared a row with. The gallery styles its own controls and leaves the components alone. */
.gallery > section > button {
  background: #fff;
  border: 1px solid #d1d5db;
  border-radius: 6px;
  cursor: pointer;
  margin-bottom: 12px;
  padding: 4px 10px;
}
</style>
