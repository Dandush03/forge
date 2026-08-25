/**
 * The jobs table's arithmetic and its wording.
 *
 * The purge prompts are tested as strings because their exact wording is the last
 * thing between an operator and a table they cannot get back — "affects all
 * matching rows, not just the rows visible on screen" is the sentence that stops
 * the mistake, and a refactor that drops it should fail here.
 */
import { describe, expect, it } from 'vitest'

import type { JobRowDto } from '../src/api/generated'
import {
  CONFIRM_THRESHOLD,
  bulkPrompt,
  bulkVerb,
  failedCopy,
  heartbeatCell,
  noFilters,
  pageLabel,
  prettyStatus,
  purgePrompt,
  readHistory,
  retryAllNote,
  toFilterDto,
  truncate,
} from '../src/panel/jobs'

const NOW = Date.parse('2026-08-22T12:00:00Z')

/** A row with only what the cell functions read. */
function row(over: Partial<JobRowDto> = {}): JobRowDto {
  return {
    id: 'j1',
    queue_name: 'default',
    kind: 'demo',
    status: 'in_progress',
    priority: 0,
    attempts: 1,
    max_attempts: 3,
    enqueued_at: '2026-08-22T11:59:00Z',
    scheduled_at: '2026-08-22T11:59:00Z',
    started_at: null,
    completed_at: null,
    last_error: null,
    process_id: null,
    dedupe_key: null,
    heartbeat_at: null,
    ...over,
  }
}

describe('toFilterDto', () => {
  it('sends empty lists for an unset filter, never a list holding an empty string', () => {
    // `['']` matches nothing, and an empty table reads to the operator as an empty
    // queue.
    expect(toFilterDto(noFilters())).toEqual({
      queues: [],
      kinds: [],
      statuses: [],
      from: null,
      to: null,
      payload_search: null,
    })
  })

  it('carries each set field through', () => {
    const dto = toFilterDto({ queue: 'mail', kind: 'send', status: 'dead', search: 'user-9' })
    expect(dto.queues).toEqual(['mail'])
    expect(dto.kinds).toEqual(['send'])
    expect(dto.statuses).toEqual(['dead'])
    expect(dto.payload_search).toBe('user-9')
  })

  it('treats whitespace-only search as no search', () => {
    expect(toFilterDto({ ...noFilters(), search: '   ' }).payload_search).toBeNull()
  })
})

describe('prettyStatus', () => {
  it('titles the schema values', () => {
    expect(prettyStatus('in_progress')).toBe('In progress')
    expect(prettyStatus('dead')).toBe('Dead')
  })

  it('does not guess at a status it does not know', () => {
    expect(prettyStatus('zombie')).toBe('?')
  })
})

describe('heartbeatCell', () => {
  it('shows a dash for a terminal row rather than a stale heartbeat', () => {
    expect(heartbeatCell(row({ status: 'done' }), NOW).label).toBe('—')
  })

  it('warns when a running job has never reported', () => {
    const cell = heartbeatCell(row({ heartbeat_at: null }), NOW)
    expect(cell.label).toBe('♥ —')
    expect(cell.className).toContain('is-warn')
  })

  it('is healthy for a recent beat', () => {
    const cell = heartbeatCell(row({ heartbeat_at: '2026-08-22T11:59:50Z' }), NOW)
    expect(cell.label).toBe('♥ 10s')
    expect(cell.className).toContain('is-ok')
  })

  it('goes stale at a minute — the orphan signal', () => {
    const cell = heartbeatCell(row({ heartbeat_at: '2026-08-22T11:55:00Z' }), NOW)
    expect(cell.label).toBe('♥ 5m')
    expect(cell.className).toContain('is-stale')
  })

  it('CONTROL: one second under the threshold is still healthy', () => {
    const cell = heartbeatCell(row({ heartbeat_at: '2026-08-22T11:59:01Z' }), NOW)
    expect(cell.className).toContain('is-ok')
  })

  it('counts in hours once it has been that long', () => {
    expect(heartbeatCell(row({ heartbeat_at: '2026-08-22T09:00:00Z' }), NOW).label).toBe('♥ 3h')
  })
})

describe('pageLabel', () => {
  it('names the window it is showing', () => {
    expect(pageLabel(214, 0, 50)).toBe('1–50 of 214')
    expect(pageLabel(214, 200, 14)).toBe('201–214 of 214')
  })

  it('says nothing at all when there is nothing', () => {
    expect(pageLabel(0, 0, 0)).toBe('')
  })
})

describe('purgePrompt', () => {
  it('defaults to done rows, and says the others are safe', () => {
    const prompt = purgePrompt('', '')
    expect(prompt.button).toBe('Purge done')
    expect(prompt.message).toContain('across every queue')
    expect(prompt.message).toContain('`failed` and `dead` rows are not touched')
  })

  it('follows the status sub-tab', () => {
    const prompt = purgePrompt('pending', '')
    expect(prompt.button).toBe('Purge pending')
    expect(prompt.message).toContain('not just the rows visible on screen')
  })

  it('scopes to the queue filter, in the button and in the warning', () => {
    const prompt = purgePrompt('dead', 'mail')
    expect(prompt.button).toBe('Purge dead in mail')
    expect(prompt.confirmLabel).toBe('Purge dead here')
    expect(prompt.message).toContain('in queue `mail`')
  })
})

describe('bulk actions', () => {
  it('names the verb', () => {
    expect(bulkVerb('retry')).toBe('Retry')
    expect(bulkVerb('requeue')).toBe('Requeue')
    expect(bulkVerb('delete')).toBe('Delete')
  })

  it('does not interrupt a small selection', () => {
    expect(bulkPrompt('delete', CONFIRM_THRESHOLD)).toBeNull()
  })

  it('warns past the threshold, and says the scope', () => {
    const prompt = bulkPrompt('delete', CONFIRM_THRESHOLD + 1)
    expect(prompt).toContain(`delete ${CONFIRM_THRESHOLD + 1} jobs`)
    expect(prompt).toContain('not just the ones visible')
  })
})

describe('failedCopy', () => {
  it('distinguishes the two empty states', () => {
    // "No rows" means something good on one tab and nothing at all on the other.
    expect(failedCopy('retries').empty).toBe('No jobs are currently retrying.')
    expect(failedCopy('dead').empty).toContain('nothing has exhausted its retries')
  })

  it('queries the right status for each surface', () => {
    expect(failedCopy('retries').status).toBe('failed')
    expect(failedCopy('dead').status).toBe('dead')
  })
})

describe('retryAllNote', () => {
  it('reports a clean run plainly', () => {
    expect(retryAllNote(3, 3)).toBe('Requeued 3.')
  })

  it('explains a zero rather than looking like a dead button', () => {
    expect(retryAllNote(0, 9)).toContain('skipped 9')
    expect(retryAllNote(0, 9)).toContain('dedupe key')
  })

  it('never reports negative skips when the server requeued more than we listed', () => {
    expect(retryAllNote(12, 9)).toBe('Requeued 12.')
  })
})

describe('truncate', () => {
  it('leaves a short string alone', () => {
    expect(truncate('short', 80)).toBe('short')
  })

  it('marks that it cut', () => {
    expect(truncate('abcdef', 4)).toBe('abc…')
  })

  it('counts characters, not bytes', () => {
    expect(truncate('🚀🚀🚀🚀', 3)).toBe('🚀🚀…')
  })
})

describe('readHistory', () => {
  it('reads a well-formed entry', () => {
    expect(readHistory([{ attempt: 2, at: 'now', message: 'boom' }])).toEqual([
      { attempt: 2, at: 'now', message: 'boom' },
    ])
  })

  it('renders a malformed entry blank rather than taking the drawer down', () => {
    // A drawer that will not open is the difference between diagnosing a failed job
    // and not.
    expect(readHistory([null, 'nonsense', { attempt: 'two' }])).toEqual([
      { attempt: 0, at: '', message: '' },
      { attempt: 0, at: '', message: '' },
      { attempt: 0, at: '', message: '' },
    ])
  })
})
