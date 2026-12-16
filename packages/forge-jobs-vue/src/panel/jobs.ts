/**
 * What the jobs table computes: the filter it sends, the cells it renders, and the
 * wording of the destructive buttons.
 *
 * Ported from the non-view half of `forge-jobs-ui`'s `job_table` and
 * `bulk_actions`. The purge prompts are here rather than inline because their exact
 * wording is the last thing between an operator and a table they cannot get back —
 * "affects all matching rows, not just the ones on screen" is the sentence that
 * matters, and it deserves a test.
 */
import type { JobRowDto, JobStatus, JobsFilterDto } from '../api/generated'
import { secondsSince } from './format'

/** How many rows a page holds. */
export const PAGE_SIZE = 50

/** Above this many selected rows, a bulk action asks first. */
export const CONFIRM_THRESHOLD = 500

/** A worker silent for this long is stale, and its row says so in red. */
export const STALE_HEARTBEAT_SECS = 60

/** The statuses a job can be in, in lifecycle order. */
export const JOB_STATUSES: readonly JobStatus[] = [
  'pending',
  'in_progress',
  'done',
  'failed',
  'dead',
]

/** What the operator has narrowed the table to. `''` means "no filter". */
export interface Filters {
  queue: string
  kind: string
  status: string
  search: string
}

/** An empty filter set. */
export function noFilters(): Filters {
  return { queue: '', kind: '', status: '', search: '' }
}

/**
 * The filter as the API takes it.
 *
 * Empty strings become empty lists rather than `['']`, which would match nothing
 * and read to the operator as "the queue is empty".
 */
export function toFilterDto(f: Filters): JobsFilterDto {
  const search = f.search.trim()
  return {
    queues: f.queue === '' ? [] : [f.queue],
    kinds: f.kind === '' ? [] : [f.kind],
    statuses: f.status === '' ? [] : [f.status],
    from: null,
    to: null,
    payload_search: search === '' ? null : f.search,
  }
}

/** Title case for a status, for the sub-tab labels. */
export function prettyStatus(status: string): string {
  const labels: Record<string, string> = {
    pending: 'Pending',
    in_progress: 'In progress',
    done: 'Done',
    failed: 'Failed',
    dead: 'Dead',
  }
  return labels[status] ?? '?'
}

/** The heartbeat cell: what it says and which colour it says it in. */
export interface HeartbeatCell {
  readonly label: string
  readonly className: string
}

/**
 * The heartbeat cell for one row.
 *
 * **This is what makes a stuck job visible.** A row reading `in_progress · ♥ 5m` is
 * an orphan the reaper has not reached yet — the whole point of the column. A
 * terminal row has no heartbeat to report and says so with a dash, rather than
 * showing a stale one that looks alarming.
 */
export function heartbeatCell(row: JobRowDto, now: number): HeartbeatCell {
  if (row.status !== 'in_progress') {
    return { label: '—', className: 'queue-hb is-idle' }
  }
  if (row.heartbeat_at === null) {
    return { label: '♥ —', className: 'queue-hb is-warn' }
  }
  const age = secondsSince(row.heartbeat_at, now)
  const label =
    age < 60 ? `♥ ${age}s` : age < 3600 ? `♥ ${Math.floor(age / 60)}m` : `♥ ${Math.floor(age / 3600)}h`
  return {
    label,
    className: age >= STALE_HEARTBEAT_SECS ? 'queue-hb is-stale' : 'queue-hb is-ok',
  }
}

/** `1–50 of 214`, or nothing before the first page lands. */
export function pageLabel(total: number, offset: number, rowCount: number): string {
  return rowCount === 0 && total === 0 ? '' : `${offset + 1}–${Math.min(offset + rowCount, total)} of ${total}`
}

/** What a purge button says, and what it warns before doing it. */
export interface PurgePrompt {
  /** The button's own label. */
  readonly button: string
  /** The modal's body. */
  readonly message: string
  /** The affirmative button — it names the act, never "OK". */
  readonly confirmLabel: string
}

/**
 * The wording for the purge button under the current filters.
 *
 * With no status picked it falls back to deleting `done` rows — the safety-rail
 * default, which leaves `failed` and `dead` alone. Pick a status sub-tab and the
 * button follows it, so the Pending tab offers "Purge pending" and means it.
 *
 * The queue filter scopes the purge. Without that, "Purge" from a filtered view
 * would empty every queue while the operator was looking at one.
 */
export function purgePrompt(status: string, queue: string): PurgePrompt {
  const scoped = queue !== ''
  const where = scoped ? `in queue \`${queue}\`` : 'across every queue'
  const what = status === '' ? 'done' : prettyStatus(status).toLowerCase()
  const message =
    status === ''
      ? `Delete every job with status \`done\` ${where}?\n\n` +
        'This bypasses the per-queue retention window.\n' +
        '`failed` and `dead` rows are not touched.'
      : `Delete every job with status \`${status}\` ${where}?\n\n` +
        `This affects all matching rows ${where}, not just the rows visible on screen.`
  return {
    button: scoped ? `Purge ${what} in ${queue}` : `Purge ${what}`,
    message,
    confirmLabel: scoped ? `Purge ${what} here` : `Purge ${what}`,
  }
}

/** What a bulk action does to the selected rows. */
export type BulkAction = 'retry' | 'requeue' | 'delete'

/** The verb, for a button and for a prompt. */
export function bulkVerb(action: BulkAction): string {
  return { retry: 'Retry', requeue: 'Requeue', delete: 'Delete' }[action]
}

/**
 * The warning for a bulk action over {@link CONFIRM_THRESHOLD} rows, or `null` when
 * it is small enough to just do.
 */
export function bulkPrompt(action: BulkAction, count: number): string | null {
  if (count <= CONFIRM_THRESHOLD) {
    return null
  }
  return (
    `About to ${bulkVerb(action).toLowerCase()} ${count} jobs.\n\n` +
    'This affects all selected rows, not just the ones visible.'
  )
}

/** Which failure surface a {@link FailedPanel} is showing. */
export type FailedMode = 'retries' | 'dead'

/** Everything that differs between the Retries tab and the Dead tab. */
export interface FailedCopy {
  readonly status: string
  readonly title: string
  readonly icon: string
  readonly sectionClass: string
  readonly retryAll: string
  readonly empty: string
}

/**
 * The copy for one failure surface.
 *
 * Retries are mid-flight and will run again on their own; Dead have exhausted
 * their attempts and will not. The empty states say which, because "no rows" means
 * something good in one case and nothing at all in the other.
 */
export function failedCopy(mode: FailedMode): FailedCopy {
  return mode === 'retries'
    ? {
        status: 'failed',
        title: 'Retries',
        icon: '↻',
        sectionClass: 'queue-failed is-retries',
        retryAll: 'Retry all',
        empty: 'No jobs are currently retrying.',
      }
    : {
        status: 'dead',
        title: 'Dead',
        icon: '☠',
        sectionClass: 'queue-failed is-dead',
        retryAll: 'Retry all dead',
        empty: 'No dead jobs — nothing has exhausted its retries.',
      }
}

/**
 * What a retry-all actually achieved.
 *
 * A zero here is informative, not a failure: every job whose dedupe key is already
 * queued is skipped. Without saying so, the button reads as broken.
 */
export function retryAllNote(requeued: number, shown: number): string {
  const skipped = Math.max(shown - requeued, 0)
  return skipped === 0
    ? `Requeued ${requeued}.`
    : `Requeued ${requeued}; skipped ${skipped} (a job with the same dedupe key is already queued).`
}

/** Cut a string to `max` characters, marking that it was cut. */
export function truncate(s: string, max: number): string {
  const chars = [...s]
  return chars.length <= max ? s : `${chars.slice(0, max - 1).join('')}…`
}

/** One entry of a job's error log, as the drawer reads it. */
export interface HistoryEntry {
  readonly attempt: number
  readonly at: string
  readonly message: string
}

/**
 * Read the error history out of the loosely-typed JSON the API returns.
 *
 * The entries come back as `JsonValue`, so every field is checked rather than
 * asserted — a history row that lost a field should render as a blank cell, not
 * take the drawer down with it. A drawer that will not open is the difference
 * between diagnosing a failed job and not.
 */
export function readHistory(entries: readonly unknown[]): HistoryEntry[] {
  return entries.map((raw) => {
    const entry = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
    return {
      attempt: typeof entry.attempt === 'number' ? entry.attempt : 0,
      at: typeof entry.at === 'string' ? entry.at : '',
      message: typeof entry.message === 'string' ? entry.message : '',
    }
  })
}

/**
 * The queues a status-wide action would touch, for its confirmation: each queue
 * with rows in `status`, and how many — `alpha (3), beta (1)`. "every queue" when
 * the overview has no count to show (it lags the table by a poll).
 */
export function affectedQueues(
  queues: readonly { name: string; counts: Record<string, number> }[],
  status: string,
): string {
  const hit = queues
    .filter((q) => (q.counts[status] ?? 0) > 0)
    .map((q) => `${q.name} (${q.counts[status]})`)
  return hit.length === 0 ? 'every queue' : hit.join(', ')
}

/**
 * The confirmation for a Retries / Dead bulk action. Scoped to `queue`, or — when
 * `queue` is `''` — listing every queue it reaches, because "all" on this tab used
 * to mean every queue on the server without saying so.
 */
export function failedBulkPrompt(
  action: 'retry' | 'purge',
  status: string,
  queue: string,
  affected: string,
): string {
  const where = queue === '' ? `in: ${affected}` : `in \`${queue}\``
  return action === 'retry'
    ? `Retry every \`${status}\` job ${where}?`
    : `Delete every \`${status}\` job ${where}?\n\nThis cannot be undone.`
}
