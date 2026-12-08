/**
 * Every route `forge-jobs-api` serves, typed from the Rust that serves it.
 *
 * One method per route, named for what it does rather than for its path. The
 * argument and return types come from `./generated`, which
 * `scripts/generate-ts.sh` writes from the DTOs — so a field renamed in Rust is a
 * TypeScript error here rather than `undefined` at runtime.
 *
 * **The destructive ones are marked.** `forge_jobs_api::build` is unauthenticated
 * by its own documentation and several of these delete rows. A host mounts it
 * behind its own auth; this client cannot do that for it.
 *
 * **One route is deliberately absent: `/metrics`.** It answers Prometheus text
 * exposition rather than JSON, and it is for a scraper, not a panel. A host that
 * wants it can reach it directly. `api/coverage.spec.ts` knows about this
 * exception and fails if any *other* route goes unbound.
 */
import type {
  CapabilitiesDto,
  CleanupReportDto,
  CronScheduleDto,
  CronSetDedupeRequest,
  CronSetEnabledRequest,
  CronSetExprRequest,
  DbHealthHostSeries,
  DeleteByStatusRequest,
  DeleteDoneOlderThanRequest,
  EnqueueDemoRequest,
  IdsRequest,
  JobInspectDto,
  JobRowDto,
  JobsEnqueueRequest,
  JobsListArgs,
  JobsPageDto,
  MetricSeriesBucket,
  MetricSeriesQuery,
  ProcessesQuery,
  QueueOverviewDto,
  QueueProcessDto,
  ResourceHostSeries,
  ScheduledQuery,
  SeriesQuery,
  SetBackoffRequest,
  SetMaxWorkersRequest,
  SetPausedRequest,
  SetRetentionRequest,
  StatusRequest,
  StorageInfoDto,
  TimelineBucket,
  TimelineQuery,
  WorkersOverviewDto,
} from './generated'
import type { QueryParams, QueueTransport } from './transport'
import { QueueError, segment } from './transport'

/**
 * What a server older than `GET /capabilities` offers: every route, every payload.
 *
 * Such a server answers that route `404`, and {@link QueueClient.capabilities}
 * resolves to this rather than failing — the panel then behaves exactly as it did
 * before the route existed.
 */
export const FULL_ACCESS: CapabilitiesDto = Object.freeze({
  read_only: false,
  payloads: 'full',
  payload_hidden_queues: [],
  policies_known: false,
  config_owner: null,
}) as CapabilitiesDto

/** The queue, as the panel sees it. */
export interface QueueClient {
  // ── ops ────────────────────────────────────────────────────────────────
  /** Liveness. Answers plain text, not JSON. */
  health(): Promise<string>
  /** Which backend is serving, and what it knows about itself. */
  storageInfo(): Promise<StorageInfoDto>
  /**
   * What this server lets the panel do and show: read-only, hidden payloads, who
   * owns the queues' settings. {@link FULL_ACCESS} from a server that predates it.
   */
  capabilities(): Promise<CapabilitiesDto>

  // ── reads ──────────────────────────────────────────────────────────────
  /** Every queue's snapshot — the Overview cards. */
  queueOverview(): Promise<QueueOverviewDto[]>
  /** The worker processes attached to a queue. */
  processes(query?: ProcessesQuery): Promise<QueueProcessDto[]>
  /** Workers grouped by host — the Workers tab. */
  workers(): Promise<WorkersOverviewDto>
  /** Throughput buckets for the timeline chart. */
  timeline(query?: TimelineQuery): Promise<TimelineBucket[]>
  /** One named metric over time. */
  metricSeries(query?: MetricSeriesQuery): Promise<MetricSeriesBucket[]>
  /** Per-host CPU / memory / disk. */
  resourceSeries(query?: SeriesQuery): Promise<ResourceHostSeries[]>
  /** Per-host database health. */
  dbSeries(query?: SeriesQuery): Promise<DbHealthHostSeries[]>

  // ── jobs ───────────────────────────────────────────────────────────────
  /** A page of jobs. `POST` because the filter is a body, not a query string. */
  jobs(args: JobsListArgs): Promise<JobsPageDto>
  /** The dead-letter and failed rows. */
  failed(query?: QueryParams): Promise<JobRowDto[]>
  /** Distinct job kinds, for the filter dropdown. */
  kinds(query?: QueryParams): Promise<string[]>
  /** Jobs deferred to the future. */
  scheduled(query?: ScheduledQuery): Promise<JobRowDto[]>
  /** One job in full, with its error history. */
  inspect(id: string): Promise<JobInspectDto>

  // ── job actions ────────────────────────────────────────────────────────
  /** Enqueue one job. Returns its id. */
  enqueue(body: JobsEnqueueRequest): Promise<string>
  /** Enqueue the demo job, for a host proving its wiring. */
  enqueueDemo(body: EnqueueDemoRequest): Promise<string>
  /** Run a scheduled job immediately. */
  runNow(id: string): Promise<boolean>
  /** Retry these jobs. Returns how many moved. */
  retry(body: IdsRequest): Promise<number>
  /** Retry everything failed. */
  retryAllFailed(): Promise<number>
  /** Retry everything in a status, on one queue when `queue_name` is set. */
  retryAllByStatus(body: StatusRequest): Promise<number>
  /** Put these jobs back on the queue. */
  requeue(body: IdsRequest): Promise<number>
  /** **Destructive.** Delete these jobs. */
  remove(body: IdsRequest): Promise<number>
  /** **Destructive.** Delete every job in a status. */
  removeByStatus(body: DeleteByStatusRequest): Promise<number>
  /** **Destructive.** Delete done jobs older than a cutoff. */
  removeDoneOlderThan(body: DeleteDoneOlderThanRequest): Promise<number>
  /** **Destructive.** Apply every queue's retention policy now. */
  cleanup(): Promise<CleanupReportDto>

  // ── queue settings ─────────────────────────────────────────────────────
  /** Pause or resume a queue. */
  setPaused(name: string, body: SetPausedRequest): Promise<void>
  /** How many workers a queue may run. */
  setMaxWorkers(name: string, body: SetMaxWorkersRequest): Promise<void>
  /** How long done and dead rows are kept. */
  setRetention(name: string, body: SetRetentionRequest): Promise<void>
  /** The retry backoff curve. */
  setBackoff(name: string, body: SetBackoffRequest): Promise<void>

  // ── cron ───────────────────────────────────────────────────────────────
  /** Every cron schedule. */
  cron(): Promise<CronScheduleDto[]>
  /** Turn a schedule on or off. */
  setCronEnabled(name: string, body: CronSetEnabledRequest): Promise<void>
  /** Change a schedule's expression. */
  setCronExpr(name: string, body: CronSetExprRequest): Promise<void>
  /** Change a schedule's dedupe window. */
  setCronDedupe(name: string, body: CronSetDedupeRequest): Promise<void>
  /** Fire a schedule now. Returns the id of the job it enqueued. */
  triggerCron(name: string): Promise<string>
}

/** Bind every route to a transport. */
export function createQueueClient(transport: QueueTransport): QueueClient {
  const q = (query?: object): QueryParams | undefined => query as QueryParams | undefined
  return {
    health: () => transport.get('/health'),
    storageInfo: () => transport.get('/storage/info'),
    capabilities: () =>
      transport.get<CapabilitiesDto>('/capabilities').catch((cause: unknown) => {
        if (cause instanceof QueueError && cause.status === 404) {
          return { ...FULL_ACCESS, payload_hidden_queues: [] }
        }
        throw cause
      }),

    queueOverview: () => transport.get('/queue/overview'),
    processes: (query) => transport.get('/queue/processes', q(query)),
    workers: () => transport.get('/queue/workers'),
    timeline: (query) => transport.get('/queue/timeline', q(query)),
    metricSeries: (query) => transport.get('/queue/metric-series', q(query)),
    resourceSeries: (query) => transport.get('/queue/resource-series', q(query)),
    dbSeries: (query) => transport.get('/queue/db-series', q(query)),

    jobs: (args) => transport.post('/jobs/list', args),
    failed: (query) => transport.get('/jobs/failed', query),
    kinds: (query) => transport.get('/jobs/kinds', query),
    scheduled: (query) => transport.get('/jobs/scheduled', q(query)),
    inspect: (id) => transport.get(`/jobs/inspect/${segment(id)}`),

    enqueue: (body) => transport.post('/jobs/enqueue', body),
    enqueueDemo: (body) => transport.post('/jobs/enqueue-demo', body),
    runNow: (id) => transport.post(`/jobs/run-now/${segment(id)}`),
    retry: (body) => transport.post('/jobs/retry', body),
    retryAllFailed: () => transport.post('/jobs/retry-all-failed'),
    retryAllByStatus: (body) => transport.post('/jobs/retry-all-by-status', body),
    requeue: (body) => transport.post('/jobs/requeue', body),
    remove: (body) => transport.post('/jobs/delete', body),
    removeByStatus: (body) => transport.post('/jobs/delete-by-status', body),
    removeDoneOlderThan: (body) => transport.post('/jobs/delete-done-older-than', body),
    cleanup: () => transport.post('/queue/cleanup'),

    setPaused: (name, body) => transport.post(`/queue/${segment(name)}/paused`, body),
    setMaxWorkers: (name, body) => transport.post(`/queue/${segment(name)}/max-workers`, body),
    setRetention: (name, body) => transport.post(`/queue/${segment(name)}/retention`, body),
    setBackoff: (name, body) => transport.post(`/queue/${segment(name)}/backoff`, body),

    cron: () => transport.get('/cron'),
    setCronEnabled: (name, body) => transport.post(`/cron/${segment(name)}/enabled`, body),
    setCronExpr: (name, body) => transport.post(`/cron/${segment(name)}/expr`, body),
    setCronDedupe: (name, body) => transport.post(`/cron/${segment(name)}/dedupe`, body),
    triggerCron: (name) => transport.post(`/cron/${segment(name)}/trigger`),
  }
}
