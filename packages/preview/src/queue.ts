/**
 * A fake queue for the gallery.
 *
 * An in-memory {@link QueueClient} rather than a running backend, so the panel can
 * be looked at — and driven by a browser test — with nothing behind it. Every
 * mutation is applied to the same state the reads come from, so pausing a queue or
 * retrying a job actually changes what the panel shows.
 *
 * Deterministic: a seeded generator, so a test asserting a tooltip's contents keeps
 * asserting the same number tomorrow.
 */
import type {
  CapabilitiesDto,
  CronScheduleDto,
  JobRowDto,
  QueueClient,
  QueueOverviewDto,
  TimelineBucket,
} from '@dandush03/jobs-vue'

/** A stable offset per queue name, so each one gets its own reproducible shape. */
function nameSeed(name: string): number {
  return [...name].reduce((n, c) => n + c.charCodeAt(0), 0) * 1000
}

/** A tiny LCG. Not good randomness; entirely reproducible, which is the point. */
function lcg(seed: number): () => number {
  let state = seed
  return () => {
    state = (state * 1103515245 + 12345) % 2147483648
    return state / 2147483648
  }
}

const KINDS = ['mailer.deliver', 'report.build', 'index.reconcile', 'webhook.dispatch']
const STATUSES = ['pending', 'in_progress', 'done', 'failed', 'dead']

/** The gallery's mutable world. */
interface World {
  jobs: JobRowDto[]
  queues: QueueOverviewDto[]
  cron: CronScheduleDto[]
}

/**
 * Which kind of server the fake imitates.
 *
 * `relay` is a `forge-relay` management mount: read-only, payloads hidden, every
 * queue deleting on delivery and never dead — so `done` stays at zero and a request
 * that has failed for a day shows 37 attempts against a `max_attempts` nobody
 * enforces. It is how the panel looks pointed at a relay, without running one.
 */
export interface FakeOptions {
  readonly relay?: boolean
}

/** The capabilities a fake server reports. */
function capabilitiesFor(relay: boolean): CapabilitiesDto {
  return relay
    ? {
        read_only: true,
        payloads: 'hidden',
        payload_hidden_queues: [],
        policies_known: true,
        config_owner: 'forge-relay',
      }
    : {
        read_only: false,
        payloads: 'full',
        payload_hidden_queues: [],
        policies_known: false,
        config_owner: null,
      }
}

/** A relay world: two routes, nothing done, nothing dead, long retry streaks. */
function relaySeed(now: number): World {
  const rand = lcg(20261208)
  const statuses = ['pending', 'pending', 'in_progress', 'failed']
  const routes = ['orders', 'payments']
  const jobs: JobRowDto[] = Array.from({ length: 48 }, (_, i) => {
    const status = statuses[Math.floor(rand() * statuses.length)]!
    const enqueued = new Date(now - Math.floor(rand() * 86_400) * 1000).toISOString()
    return {
      id: `req-${String(i).padStart(4, '0')}`,
      queue_name: routes[i % routes.length]!,
      kind: 'forge_relay.request',
      status,
      priority: 0,
      attempts: status === 'failed' ? 30 + Math.floor(rand() * 20) : status === 'pending' ? 0 : 1,
      max_attempts: 5,
      enqueued_at: enqueued,
      scheduled_at: enqueued,
      started_at: status === 'pending' ? null : enqueued,
      completed_at: null,
      last_error: status === 'failed' ? 'http_503' : null,
      process_id: status === 'in_progress' ? `${routes[i % 2]}-batch-host-0` : null,
      dedupe_key: null,
      heartbeat_at: status === 'in_progress' ? new Date(now - 3000).toISOString() : null,
    }
  })
  const queues: QueueOverviewDto[] = routes.map((name, r) => {
    const mine = jobs.filter((j) => j.queue_name === name)
    const of = (st: string) => mine.filter((j) => j.status === st).length
    return {
      name,
      paused: r === 1,
      max_workers: r === 0 ? 37 : 8,
      counts: {
        pending: of('pending'),
        scheduled: 0,
        in_progress: of('in_progress'),
        done: 0,
        failed: of('failed'),
        dead: 0,
      },
      // One batched worker per route: a single process row holding every in-flight job.
      processes: [
        {
          process_id: `${name}-batch-host-0`,
          queue_name: name,
          host_id: 'host-0',
          started_at: new Date(now - 3600_000).toISOString(),
          heartbeat_at: new Date(now - 2000).toISOString(),
          current_job_id: mine.find((j) => j.status === 'in_progress')?.id ?? null,
        },
      ],
      retain_done_days: 7,
      retain_dead_days: 30,
      backoff_enabled: true,
      backoff_base_seconds: 5,
      backoff_max_seconds: 300,
      throttled_until: null,
      oldest_pending_age_seconds: 12,
      policy: { delete_on_success: true, never_dead: true },
      delivered_last_hour: deliveredLastHour(name, now),
    }
  })
  return { jobs, queues, cron: [] }
}

/**
 * The server writes latency for a minute only from at least this many deliveries
 * (`forge_jobs::AGGREGATE_LATENCY_MIN_SAMPLES`); a quieter minute has counts only.
 */
const AGG_LATENCY_MIN = 5

interface Percentiles {
  readonly p50: number
  readonly p95: number
  readonly p99: number
}

/**
 * One minute of a relay route as `metric_bucket` holds it: the `agg_*` rows a
 * delete-on-success queue leaves instead of per-job events. Latency is absent when
 * fewer than {@link AGG_LATENCY_MIN} requests were delivered that minute.
 */
interface AggMinute {
  readonly enqueued: number
  readonly completed: number
  readonly failed: number
  readonly retried: number
  readonly proc: Percentiles | null
  readonly total: Percentiles | null
}

/**
 * `queue`'s aggregate row for the minute starting at `minuteMs`: a function of the
 * two, so every window asks the same minute the same question. Traffic follows a
 * slow wave with quiet stretches below the latency threshold.
 */
function aggMinute(queue: string, minuteMs: number): AggMinute {
  const rand = lcg(Math.floor(minuteMs / 60_000) + nameSeed(queue))
  rand()
  const t = minuteMs / 60_000
  const wave = Math.max(Math.sin(t / 9) * 18 + Math.sin(t / 170) * 14 + 26, 0)
  const completed = Math.round(wave * (queue === 'payments' ? 0.4 : 1) + rand() * 6)
  const timed = completed >= AGG_LATENCY_MIN
  const proc = 80 + Math.round(rand() * 120)
  const total = proc + 40 + Math.round(rand() * 200)
  return {
    enqueued: completed + Math.round(rand() * 3),
    completed,
    failed: 0,
    retried: Math.round(rand() * 2),
    proc: timed ? { p50: proc, p95: proc * 3, p99: proc * 6 } : null,
    total: timed ? { p50: total, p95: total * 3, p99: total * 8 } : null,
  }
}

/** What a relay card shows beside its counts: deliveries in the last hour. */
function deliveredLastHour(queue: string, now: number): number {
  const last = now - (now % 60_000) - 60_000
  let n = 0
  for (let m = last - 59 * 60_000; m <= last; m += 60_000) {
    n += aggMinute(queue, m).completed
  }
  return n
}

/** Percentiles merged the way the server merges them: p50 count-weighted, the tail worst. */
class LatencyMerge {
  private n = 0
  private p50Sum = 0
  private p95 = 0
  private p99 = 0

  add(n: number, p: Percentiles | null): void {
    if (p === null || n === 0) {
      return
    }
    this.n += n
    this.p50Sum += p.p50 * n
    this.p95 = Math.max(this.p95, p.p95)
    this.p99 = Math.max(this.p99, p.p99)
  }

  get(): Percentiles {
    return this.n === 0
      ? { p50: 0, p95: 0, p99: 0 }
      : { p50: Math.round(this.p50Sum / this.n), p95: this.p95, p99: this.p99 }
  }
}

/**
 * A relay's timeline, folded from its per-minute aggregate rows as
 * `forge-jobs-api` folds them: a minute is in the window when it starts inside it
 * and lands whole in the bucket holding its start, there is no `started` count,
 * and a window finer than a minute says so.
 */
function relayBuckets(
  queues: readonly string[],
  from: number,
  to: number,
  bucketSecs: number,
): TimelineBucket[] {
  const n = Math.max(Math.min(Math.floor((to - from) / 1000 / bucketSecs), 400), 1)
  const out = Array.from({ length: n }, (_, i) => ({
    at: new Date(from + i * bucketSecs * 1000).toISOString(),
    enqueued: 0,
    retried: 0,
    completed: 0,
    failed: 0,
    proc: new LatencyMerge(),
    total: new LatencyMerge(),
  }))
  const end = from + n * bucketSecs * 1000
  // A minute is in the window when it starts inside it.
  for (let m = Math.ceil(from / 60_000) * 60_000; m < end; m += 60_000) {
    const i = Math.floor((m - from) / 1000 / bucketSecs)
    const b = out[i]
    if (b === undefined) {
      continue
    }
    for (const queue of queues) {
      const row = aggMinute(queue, m)
      b.enqueued += row.enqueued
      b.completed += row.completed
      b.failed += row.failed
      b.retried += row.retried
      b.proc.add(row.completed, row.proc)
      b.total.add(row.completed, row.total)
    }
  }
  return out.map((b) => {
    const proc = b.proc.get()
    const total = b.total.get()
    return {
      at: b.at,
      enqueued: b.enqueued,
      started: 0,
      retried: b.retried,
      completed: b.completed,
      failed: b.failed,
      processing_p50_ms: proc.p50,
      processing_p95_ms: proc.p95,
      processing_p99_ms: proc.p99,
      total_p50_ms: total.p50,
      total_p95_ms: total.p95,
      total_p99_ms: total.p99,
      aggregate_minute_resolution: bucketSecs < 60,
    }
  })
}

/** Build the world, at a fixed instant so every label is reproducible. */
function seed(now: number): World {
  const rand = lcg(20260822)
  const jobs: JobRowDto[] = Array.from({ length: 137 }, (_, i) => {
    const status = STATUSES[Math.floor(rand() * STATUSES.length)]!
    const enqueued = new Date(now - Math.floor(rand() * 3600) * 1000).toISOString()
    return {
      id: `job-${String(i).padStart(4, '0')}`,
      // A few land on `reports`, the queue nobody is running — so the Workers tab's warning is
      // about work that is genuinely stuck rather than a phantom.
      queue_name: i % 17 === 0 ? 'reports' : i % 4 === 0 ? 'mail' : 'default',
      kind: KINDS[Math.floor(rand() * KINDS.length)]!,
      status,
      priority: Math.floor(rand() * 3),
      attempts: status === 'pending' ? 0 : 1 + Math.floor(rand() * 3),
      max_attempts: 5,
      enqueued_at: enqueued,
      scheduled_at:
        i % 11 === 0 ? new Date(now + (60 + i * 30) * 1000).toISOString() : enqueued,
      started_at: status === 'pending' ? null : enqueued,
      completed_at: status === 'done' || status === 'dead' ? enqueued : null,
      last_error:
        status === 'failed' || status === 'dead'
          ? 'ConnectionRefused: upstream refused the connection after 3 attempts'
          : null,
      process_id: status === 'in_progress' ? 'worker-a-0' : null,
      dedupe_key: null,
      heartbeat_at:
        status === 'in_progress'
          ? new Date(now - Math.floor(rand() * 120) * 1000).toISOString()
          : null,
    }
  })
  const counts = (name: string) => {
    const mine = jobs.filter((j) => j.queue_name === name)
    const of = (s: string) => mine.filter((j) => j.status === s).length
    return {
      pending: of('pending'),
      scheduled: mine.filter((j) => j.scheduled_at > j.enqueued_at).length,
      in_progress: of('in_progress'),
      done: of('done'),
      failed: of('failed'),
      dead: of('dead'),
    }
  }
  /**
   * Three queues, and the third is the interesting one.
   *
   * `reports` is configured with **no workers** — which is exactly the state the Workers tab's
   * warning banner exists for. It used to be named only in `unassigned_queues`, appearing nowhere
   * else in this world, so the banner warned about a queue the panel never listed. A demo that
   * cannot explain its own warning reads as a bug in the product.
   */
  const roster = [
    { name: 'default', maxWorkers: 8, processes: 2 },
    { name: 'mail', maxWorkers: 2, processes: 1 },
    { name: 'reports', maxWorkers: 0, processes: 0 },
  ]
  const queues: QueueOverviewDto[] = roster.map(({ name, maxWorkers, processes }) => ({
    name,
    paused: false,
    max_workers: maxWorkers,
    counts: counts(name),
    processes: Array.from({ length: processes }, (_, p) => ({
      process_id: `${name}-worker-${p}`,
      queue_name: name,
      host_id: `host-${p}`,
      started_at: new Date(now - 7200_000).toISOString(),
      heartbeat_at: new Date(now - p * 20_000).toISOString(),
      current_job_id: p === 0 ? 'job-0004' : null,
    })),
    retain_done_days: 7,
    retain_dead_days: 30,
    backoff_enabled: true,
    backoff_base_seconds: 60,
    backoff_max_seconds: 3600,
    throttled_until: null,
    oldest_pending_age_seconds: 42,
    policy: { delete_on_success: false, never_dead: false },
    delivered_last_hour: null,
  }))
  const cron: CronScheduleDto[] = [
    {
      name: 'nightly-reindex',
      kind: 'index.reconcile',
      payload: { full: true },
      queue_name: 'default',
      cron_expr: '0 3 * * *',
      enabled: true,
      max_attempts: 3,
      dedupe_key: 'nightly-reindex',
      last_fired_at: new Date(now - 3600_000).toISOString(),
      next_fire_at: new Date(now + 1800_000).toISOString(),
      last_error: null,
      created_at: new Date(now - 86_400_000).toISOString(),
      updated_at: new Date(now - 86_400_000).toISOString(),
      payload_redacted: false,
    },
    {
      name: 'hourly-digest',
      kind: 'mailer.deliver',
      payload: {},
      queue_name: null,
      cron_expr: '0 * * * *',
      enabled: false,
      max_attempts: 1,
      dedupe_key: null,
      last_fired_at: new Date(now - 7200_000).toISOString(),
      next_fire_at: null,
      last_error: 'SMTP timeout after 30s',
      created_at: new Date(now - 86_400_000).toISOString(),
      updated_at: new Date(now - 3600_000).toISOString(),
      payload_redacted: false,
    },
  ]
  return { jobs, queues, cron }
}

/** Buckets across a window, with a shape that exercises every series. */
function buckets(from: number, to: number, bucketSecs: number): TimelineBucket[] {
  const rand = lcg(Math.floor(from / 1000))
  const n = Math.max(Math.min(Math.floor((to - from) / 1000 / bucketSecs), 400), 1)
  return Array.from({ length: n }, (_, i) => {
    const wave = Math.sin((i / n) * Math.PI * 2) * 30 + 50
    const enqueued = Math.round(wave + rand() * 15)
    return {
      at: new Date(from + i * bucketSecs * 1000).toISOString(),
      enqueued,
      started: enqueued,
      retried: Math.round(rand() * 4),
      completed: Math.round(enqueued * 0.9),
      failed: Math.round(rand() * 3),
      processing_p50_ms: 40 + Math.round(rand() * 60),
      processing_p95_ms: 400 + Math.round(rand() * 600),
      processing_p99_ms: 1500 + Math.round(rand() * 3000),
      total_p50_ms: 200 + Math.round(rand() * 400),
      total_p95_ms: 2000 + Math.round(rand() * 4000),
      total_p99_ms: 9000 + Math.round(rand() * 20000),
      aggregate_minute_resolution: false,
    }
  })
}

/** Per-host series for the Resources and DB-health panels. */
function hostSeries(from: number, bucketSecs: number, n: number) {
  const rand = lcg(7)
  return ['host-0', 'host-1'].map((host, h) => ({
    host,
    name: `api-worker-${h}`,
    buckets: Array.from({ length: n }, (_, i) => ({
      at: new Date(from + i * bucketSecs * 1000).toISOString(),
      cpu_pct: 8 + rand() * 30 + h * 10,
      rss_bytes: (180 + rand() * 60 + h * 40) * 1024 * 1024,
      disk_read_bytes: rand() * 4 * 1024 * 1024,
      disk_write_bytes: rand() * 2 * 1024 * 1024,
      disk_used_pct: 41 + h * 7 + rand() * 3,
      read_p50_ms: 1 + rand() * 2,
      read_p95_ms: 4 + rand() * 6,
      read_p99_ms: 12 + rand() * 20,
      reads_per_min: 200 + rand() * 300,
      write_p50_ms: 2 + rand() * 3,
      write_p95_ms: 9 + rand() * 12,
      write_p99_ms: 30 + rand() * 40,
      writes_per_min: 60 + rand() * 90,
      pool_active: Math.round(2 + rand() * 6),
      pool_idle: Math.round(rand() * 4),
      pool_max: 10,
      pool_used_pct: 20 + rand() * 50,
      db_size_bytes: 512 * 1024 * 1024,
      wal_bytes: 8 * 1024 * 1024,
    })),
  }))
}

/** How many buckets a window of `bucketSecs` holds, capped for sanity. */
function bucketCount(from: string, to: string, bucketSecs: number): number {
  const span = (Date.parse(to) - Date.parse(from)) / 1000
  return Math.max(Math.min(Math.floor(span / bucketSecs), 400), 1)
}

/**
 * A queue client backed by memory.
 *
 * `now` is a parameter so the gallery's timestamps are fixed relative to page load
 * rather than to wall-clock time, which keeps a browser test's assertions stable.
 */
export function fakeQueue(now = Date.now(), options: FakeOptions = {}): QueueClient {
  const relay = options.relay === true
  const world = relay ? relaySeed(now) : seed(now)
  const byId = (id: string) => world.jobs.find((j) => j.id === id)
  const setStatus = (ids: string[], status: string) => {
    let n = 0
    for (const id of ids) {
      const job = byId(id)
      if (job !== undefined) {
        job.status = status
        n += 1
      }
    }
    return n
  }

  return {
    health: () => Promise.resolve('ok'),
    storageInfo: () => Promise.resolve({ backend: 'sqlite', detail: 'gallery' } as never),
    capabilities: () => Promise.resolve(capabilitiesFor(relay)),

    // Fresh rows, as a server answers: a change must show through a re-fetch.
    queueOverview: () => Promise.resolve(world.queues.map((queue) => ({ ...queue }))),
    processes: () => Promise.resolve(world.queues.flatMap((q) => q.processes)),
    workers: () =>
      Promise.resolve({
        workers: [
          {
            host_id: 'host-0',
            worker_name: 'api-worker-0',
            queues: ['default', 'mail'],
            slots: [
              { queue_name: 'default', slots: 6 },
              { queue_name: 'mail', slots: 2 },
            ],
            workers_live: 8,
            in_flight: 3,
            heartbeat_at: new Date(now - 4000).toISOString(),
            heartbeat_age_seconds: 4,
          },
          {
            host_id: 'host-1',
            worker_name: null,
            queues: ['default'],
            slots: [],
            workers_live: 2,
            in_flight: 0,
            heartbeat_at: new Date(now - 140_000).toISOString(),
            heartbeat_age_seconds: 140,
          },
        ],
        unassigned_queues: ['reports'],
      }),
    timeline: (query) =>
      Promise.resolve(
        query === undefined
          ? []
          : relay
            ? relayBuckets(
                world.queues.map((q) => q.name),
                Date.parse(query.from),
                Date.parse(query.to),
                query.bucket_secs,
              )
            : buckets(Date.parse(query.from), Date.parse(query.to), query.bucket_secs),
      ),
    // Seeded by queue name as well as by window, so two queues do not draw the same curve —
    // which is what made the per-queue panel look like it was ignoring its own tabs.
    metricSeries: (query) =>
      Promise.resolve(
        query === undefined
          ? []
          : (relay
              ? // The rollup's series never go finer than its minute.
                relayBuckets(
                  [query.queue],
                  Date.parse(query.from),
                  Date.parse(query.to),
                  Math.max(query.bucket_secs, 60),
                )
              : buckets(
                  Date.parse(query.from) + nameSeed(query.queue),
                  Date.parse(query.to),
                  query.bucket_secs,
                )
            ).map((b) => ({
              at: b.at,
              enqueued: b.enqueued,
              completed: b.completed,
              failed: b.failed,
              proc_p50_ms: b.processing_p50_ms,
              proc_p95_ms: b.processing_p95_ms,
              proc_p99_ms: b.processing_p99_ms,
              total_p50_ms: b.total_p50_ms,
              total_p95_ms: b.total_p95_ms,
              total_p99_ms: b.total_p99_ms,
            })),
      ),
    resourceSeries: (query) =>
      Promise.resolve(
        query === undefined
          ? []
          : hostSeries(
              Date.parse(query.from),
              query.bucket_secs,
              bucketCount(query.from, query.to, query.bucket_secs),
            ),
      ),
    dbSeries: (query) =>
      Promise.resolve(
        query === undefined
          ? []
          : hostSeries(
              Date.parse(query.from),
              query.bucket_secs,
              bucketCount(query.from, query.to, query.bucket_secs),
            ),
      ),

    jobs: (args) => {
      const f = args.filter
      const matched = world.jobs.filter(
        (j) =>
          (f.queues.length === 0 || f.queues.includes(j.queue_name)) &&
          (f.kinds.length === 0 || f.kinds.includes(j.kind)) &&
          (f.statuses.length === 0 || f.statuses.includes(j.status)) &&
          (f.payload_search === null || j.id.includes(f.payload_search)),
      )
      return Promise.resolve({
        rows: matched.slice(args.offset, args.offset + args.limit),
        total: matched.length,
        limit: args.limit,
        offset: args.offset,
      })
    },
    failed: () => Promise.resolve(world.jobs.filter((j) => j.status === 'failed')),
    kinds: (query) => {
      const scope = (query as { queue_name?: string } | undefined)?.queue_name
      const pool = scope === undefined ? world.jobs : world.jobs.filter((j) => j.queue_name === scope)
      return Promise.resolve([...new Set(pool.map((j) => j.kind))].sort())
    },
    scheduled: () =>
      Promise.resolve(
        world.jobs.filter((j) => j.status === 'pending' && j.scheduled_at > j.enqueued_at),
      ),
    inspect: (id) => {
      const row = byId(id)
      return row === undefined
        ? Promise.reject(new Error(`no such job: ${id}`))
        : Promise.resolve({
            row,
            // A relay withholds the payload: it carries signed requests, not data to browse.
            payload: relay ? null : { to: 'someone@example.test', attempt: row.attempts },
            payload_redacted: relay,
            error_history:
              row.last_error === null
                ? []
                : [{ attempt: row.attempts, at: row.enqueued_at, message: row.last_error }],
          })
    },

    enqueue: () => Promise.resolve('job-new'),
    enqueueDemo: () => {
      world.jobs.unshift({
        ...world.jobs[0]!,
        id: `job-demo-${world.jobs.length}`,
        kind: 'demo.noop',
        status: 'pending',
      })
      return Promise.resolve('job-demo')
    },
    runNow: (id) => {
      const job = byId(id)
      if (job !== undefined) {
        job.scheduled_at = job.enqueued_at
      }
      return Promise.resolve(job !== undefined)
    },
    retry: (body) => Promise.resolve(setStatus(body.ids, 'pending')),
    retryAllFailed: () =>
      Promise.resolve(setStatus(world.jobs.filter((j) => j.status === 'failed').map((j) => j.id), 'pending')),
    retryAllByStatus: (body) =>
      Promise.resolve(
        setStatus(
          world.jobs
            .filter(
              (j) =>
                j.status === body.status &&
                (body.queue_name === null || body.queue_name === undefined || j.queue_name === body.queue_name),
            )
            .map((j) => j.id),
          'pending',
        ),
      ),
    requeue: (body) => Promise.resolve(setStatus(body.ids, 'pending')),
    remove: (body) => {
      const before = world.jobs.length
      world.jobs = world.jobs.filter((j) => !body.ids.includes(j.id))
      return Promise.resolve(before - world.jobs.length)
    },
    removeByStatus: (body) => {
      const before = world.jobs.length
      world.jobs = world.jobs.filter(
        (j) =>
          j.status !== body.status ||
          (body.queue_name !== null && body.queue_name !== undefined && j.queue_name !== body.queue_name),
      )
      return Promise.resolve(before - world.jobs.length)
    },
    removeDoneOlderThan: () => {
      const before = world.jobs.length
      world.jobs = world.jobs.filter((j) => j.status !== 'done')
      return Promise.resolve(before - world.jobs.length)
    },
    cleanup: () => Promise.resolve({ done_deleted: 3, dead_deleted: 1 } as never),

    setPaused: (name, body) => {
      const queue = world.queues.find((q) => q.name === name)
      if (queue !== undefined) {
        queue.paused = body.paused
      }
      return Promise.resolve()
    },
    setMaxWorkers: (name, body) => {
      const queue = world.queues.find((q) => q.name === name)
      if (queue !== undefined) {
        queue.max_workers = body.n
      }
      return Promise.resolve()
    },
    setRetention: (name, body) => {
      const queue = world.queues.find((q) => q.name === name)
      if (queue !== undefined) {
        queue.retain_done_days = body.done_days
        queue.retain_dead_days = body.dead_days
      }
      return Promise.resolve()
    },
    setBackoff: (name, body) => {
      const queue = world.queues.find((q) => q.name === name)
      if (queue !== undefined) {
        queue.backoff_enabled = body.enabled
        queue.backoff_base_seconds = body.base_seconds
        queue.backoff_max_seconds = body.max_seconds
      }
      return Promise.resolve()
    },

    cron: () => Promise.resolve(world.cron),
    setCronEnabled: (name, body) => {
      const row = world.cron.find((c) => c.name === name)
      if (row !== undefined) {
        row.enabled = body.enabled
      }
      return Promise.resolve()
    },
    setCronExpr: (name, body) => {
      const row = world.cron.find((c) => c.name === name)
      if (row !== undefined) {
        row.cron_expr = body.expr
      }
      return Promise.resolve()
    },
    setCronDedupe: (name, body) => {
      const row = world.cron.find((c) => c.name === name)
      if (row !== undefined) {
        row.dedupe_key = body.dedupe ? name : null
      }
      return Promise.resolve()
    },
    triggerCron: (name) => {
      const row = world.cron.find((c) => c.name === name)
      if (row !== undefined) {
        row.last_fired_at = new Date(now).toISOString()
      }
      return Promise.resolve('job-cron')
    },
  }
}
