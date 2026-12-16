/**
 * Mounting a panel component against a stub queue.
 *
 * The stub is a full {@link QueueClient} of `vi.fn()`s with sensible empty answers,
 * so a test overrides only the call it cares about — and a component that starts
 * calling a new route fails loudly here rather than silently rendering nothing.
 */
import { mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { vi } from 'vitest'
import type { Component } from 'vue'
import type { Ref } from 'vue'
import { defineComponent, h, provide, ref } from 'vue'

import type { QueueClient } from '../src/api/client'
import type {
  CapabilitiesDto,
  CronScheduleDto,
  JobRowDto,
  QueueOverviewDto,
  QueueProcessDto,
  TimelineBucket,
  WorkerDto,
} from '../src/api/generated'
import { PANEL_STATE } from '../src/panel/access'
import type { Confirmer } from '../src/panel/context'
import { CONFIRMER, POLL_INTERVAL, QUEUE_CLIENT, REFRESH_TICK, createConfirmer } from '../src/panel/context'

/** Every method a stub client carries, spied. */
export type StubClient = { [K in keyof QueueClient]: ReturnType<typeof vi.fn> } & QueueClient

/** A client answering every route with an empty-but-valid shape. */
export function stubClient(over: Partial<Record<keyof QueueClient, unknown>> = {}): StubClient {
  const base: Record<string, unknown> = {
    health: 'ok',
    storageInfo: { backend: 'sqlite' },
    capabilities: {
      read_only: false,
      payloads: 'full',
      payload_hidden_queues: [],
      policies_known: false,
      config_owner: null,
    },
    queueOverview: [],
    processes: [],
    workers: { workers: [], unassigned_queues: [] },
    timeline: [],
    metricSeries: [],
    resourceSeries: [],
    dbSeries: [],
    jobs: { rows: [], total: 0, limit: 50, offset: 0 },
    failed: [],
    kinds: [],
    scheduled: [],
    inspect: null,
    enqueue: 'id',
    enqueueDemo: 'id',
    runNow: true,
    retry: 0,
    retryAllFailed: 0,
    retryAllByStatus: 0,
    requeue: 0,
    remove: 0,
    removeByStatus: 0,
    removeDoneOlderThan: 0,
    cleanup: { done_deleted: 0, dead_deleted: 0 },
    setPaused: undefined,
    setMaxWorkers: undefined,
    setRetention: undefined,
    setBackoff: undefined,
    cron: [],
    setCronEnabled: undefined,
    setCronExpr: undefined,
    setCronDedupe: undefined,
    triggerCron: 'id',
  }
  const client: Record<string, unknown> = {}
  for (const [name, value] of Object.entries({ ...base, ...over })) {
    client[name] = typeof value === 'function' ? vi.fn(value as never) : vi.fn().mockResolvedValue(value)
  }
  return client as unknown as StubClient
}

/** Full access, as an old server's 404 resolves to. */
export const FULL: CapabilitiesDto = {
  read_only: false,
  payloads: 'full',
  payload_hidden_queues: [],
  policies_known: false,
  config_owner: null,
}

/** What a `forge-relay` management mount reports. */
export const RELAY: CapabilitiesDto = {
  read_only: true,
  payloads: 'hidden',
  payload_hidden_queues: [],
  policies_known: true,
  config_owner: 'forge-relay',
}

/** What {@link mountPanel} hands back. */
export interface Mounted {
  wrapper: VueWrapper
  client: StubClient
  confirmer: Confirmer
  /** The panel-wide refresh tick, so a test can stand in for a mutation elsewhere. */
  tick: Ref<number>
}

/**
 * Mount `component` under the panel's context.
 *
 * The context comes from a wrapping parent, because Vue's `inject` reads the
 * *parent's* provides — a component cannot see what it provided itself.
 */
export function mountPanel(
  component: Component,
  props: Record<string, unknown> = {},
  client: StubClient = stubClient(),
  state?: { capabilities?: CapabilitiesDto | null; queues?: QueueOverviewDto[] },
): Mounted {
  const confirmer = createConfirmer()
  const tick = ref(0)
  const wrapper = mount(
    defineComponent({
      setup() {
        provide(QUEUE_CLIENT, client)
        provide(CONFIRMER, confirmer)
        // Manual cadence: these tests drive refreshes themselves, and a live timer
        // in a test is a race waiting to be reported as a flake.
        provide(POLL_INTERVAL, ref(0))
        provide(REFRESH_TICK, tick)
        if (state !== undefined) {
          provide(PANEL_STATE, {
            capabilities: ref(state.capabilities === undefined ? FULL : state.capabilities),
            queues: ref(state.queues ?? []),
          })
        }
        return () => h(component, props)
      },
    }),
    { attachTo: document.body },
  )
  return { wrapper, client, confirmer, tick }
}

/** Let every pending promise and render settle. */
export async function settle(wrapper: VueWrapper): Promise<void> {
  await Promise.resolve()
  await Promise.resolve()
  await wrapper.vm.$nextTick()
  await Promise.resolve()
  await wrapper.vm.$nextTick()
}

/** A job row, with only the fields a test cares about overridden. */
export function jobRow(over: Partial<JobRowDto> = {}): JobRowDto {
  return {
    id: 'job-1',
    queue_name: 'default',
    kind: 'demo',
    status: 'pending',
    priority: 0,
    attempts: 0,
    max_attempts: 3,
    enqueued_at: '2026-08-22T11:00:00Z',
    scheduled_at: '2026-08-22T11:00:00Z',
    started_at: null,
    completed_at: null,
    last_error: null,
    process_id: null,
    dedupe_key: null,
    heartbeat_at: null,
    ...over,
  }
}

/** A worker process attached to a queue. */
export function processRow(over: Partial<QueueProcessDto> = {}): QueueProcessDto {
  return {
    process_id: 'proc-1',
    queue_name: 'default',
    host_id: 'host-1',
    started_at: '2026-08-22T10:00:00Z',
    heartbeat_at: '2026-08-22T11:59:50Z',
    current_job_id: null,
    ...over,
  }
}

/** A queue's overview row. */
export function queueRow(over: Partial<QueueOverviewDto> = {}): QueueOverviewDto {
  return {
    name: 'default',
    paused: false,
    max_workers: 4,
    counts: { pending: 0, scheduled: 0, in_progress: 0, done: 0, failed: 0, dead: 0 },
    processes: [],
    retain_done_days: 7,
    retain_dead_days: 30,
    backoff_enabled: true,
    backoff_base_seconds: 60,
    backoff_max_seconds: 3600,
    throttled_until: null,
    oldest_pending_age_seconds: 0,
    policy: { delete_on_success: false, never_dead: false },
    delivered_last_hour: null,
    ...over,
  }
}

/** A cron schedule row. */
export function cronRow(over: Partial<CronScheduleDto> = {}): CronScheduleDto {
  return {
    name: 'nightly',
    kind: 'reindex',
    payload: {},
    queue_name: 'default',
    cron_expr: '0 3 * * *',
    enabled: true,
    max_attempts: 3,
    dedupe_key: null,
    last_fired_at: null,
    next_fire_at: null,
    last_error: null,
    created_at: '2026-08-01T00:00:00Z',
    updated_at: '2026-08-01T00:00:00Z',
    payload_redacted: false,
    ...over,
  }
}

/** A worker card's row. */
export function workerRow(over: Partial<WorkerDto> = {}): WorkerDto {
  return {
    host_id: 'host-1',
    worker_name: null,
    queues: ['default'],
    slots: [{ queue_name: 'default', slots: 2 }],
    workers_live: 2,
    in_flight: 1,
    heartbeat_at: '2026-08-22T11:59:50Z',
    heartbeat_age_seconds: 10,
    ...over,
  }
}

/** A timeline bucket. */
export function timelineBucket(over: Partial<TimelineBucket> = {}): TimelineBucket {
  return {
    at: '2026-08-22T11:00:00Z',
    enqueued: 0,
    started: 0,
    retried: 0,
    completed: 0,
    failed: 0,
    processing_p50_ms: 0,
    processing_p95_ms: 0,
    processing_p99_ms: 0,
    total_p50_ms: 0,
    total_p95_ms: 0,
    total_p99_ms: 0,
    aggregate_minute_resolution: false,
    ...over,
  }
}
