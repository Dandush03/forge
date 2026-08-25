/**
 * The panel's tabs, as names a URL can carry.
 *
 * Its own module because a `<script setup>` block cannot export a runtime value — and because a
 * host needs to validate a name from an address bar *before* it has a panel to hand it to.
 */

/**
 * The eight surfaces, in the order they are shown.
 *
 * Each exists so an operator never sees the whole of the queue's state at once — see `QueuePanel`
 * for what each one answers.
 */
export const TABS = [
  'Overview',
  'Jobs',
  'Scheduled',
  'Retries',
  'Dead',
  'Cron',
  'Queues',
  'Workers',
] as const

/** The name of a tab, which is also what a host puts in a URL. */
export type TabName = (typeof TABS)[number]

/**
 * Whether a string names a tab.
 *
 * For a host to check a value out of the address bar with. A stale bookmark naming a tab that no
 * longer exists should land on the default, not on an empty panel.
 */
export function isTabName(value: string | null | undefined): value is TabName {
  return TABS.includes(value as TabName)
}

/**
 * A tab's URL segment: lowercase, hyphenated.
 *
 * `/queues`, not `/#Queues`. A path is what a reader expects to be able to type, edit and share;
 * a capitalised hash fragment is an implementation detail leaking into the address bar.
 */
export function tabSlug(name: TabName): string {
  return name.toLowerCase().replace(/\s+/g, '-')
}

/**
 * The tab a URL segment names, or `null`.
 *
 * Case-insensitive, because a hand-typed or hand-edited URL is the point of having paths at all.
 * `null` rather than a default, so the caller decides whether an unknown segment is a redirect or
 * a not-found — a library cannot know.
 */
export function tabFromSlug(slug: string | null | undefined): TabName | null {
  if (slug === null || slug === undefined) {
    return null
  }
  const wanted = slug.trim().toLowerCase().replace(/^\/+|\/+$/g, '')
  return TABS.find((name) => tabSlug(name) === wanted) ?? null
}
