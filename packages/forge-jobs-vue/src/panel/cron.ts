/**
 * The wording of a cron row.
 *
 * Ported from the label helpers in `forge-jobs-ui::cron`. Relative labels, not
 * absolute ones, because the runtime evaluates cron in **UTC** so the cadence is
 * stable across replicas — "in 5m" means the same thing wherever the operator is,
 * and an absolute time would need a timezone caveat on every row. The absolute
 * pair goes in the hover title, where there is room to say which zone is which.
 */

/** A short duration — the largest unit that fits, and nothing more. */
export function shortDuration(secs: number): string {
  if (secs < 60) {
    return `${secs}s`
  }
  if (secs < 3600) {
    return `${Math.floor(secs / 60)}m`
  }
  if (secs < 86400) {
    return `${Math.floor(secs / 3600)}h`
  }
  return `${Math.floor(secs / 86400)}d`
}

/**
 * When something fired, or will.
 *
 * Anything within five seconds either way reads "just now": a schedule firing at
 * this instant flickering between "in 1s" and "1s ago" is noise, not information.
 */
export function relativeLabel(
  when: string | null,
  pastSuffix: string,
  futurePrefix: string,
  now: number,
): string {
  if (when === null) {
    return '—'
  }
  const secs = Math.round((new Date(when).getTime() - now) / 1000)
  if (Math.abs(secs) < 5) {
    return 'just now'
  }
  return secs > 0
    ? `${futurePrefix} ${shortDuration(secs)}`
    : `${shortDuration(-secs)} ${pastSuffix}`
}

/**
 * An absolute time in both the viewer's zone and UTC.
 *
 * Both, deliberately: the operator reads their own wall clock, and the expression
 * they are about to edit is evaluated in UTC.
 */
export function absoluteBoth(when: string | null): string {
  if (when === null) {
    return '—'
  }
  const d = new Date(when)
  const pad = (n: number) => String(n).padStart(2, '0')
  const local = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
  const utc = `${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}`
  return `${local} (local) · ${utc} UTC`
}

/** What the pause/resume button says, given what it is doing. */
export function toggleLabel(enabled: boolean, busy: boolean): string {
  if (busy) {
    return enabled ? 'Pausing…' : 'Resuming…'
  }
  return enabled ? 'Pause' : 'Resume'
}
