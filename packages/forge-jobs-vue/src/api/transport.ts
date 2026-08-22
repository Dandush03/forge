/**
 * How the panel reaches the queue.
 *
 * **A seam, not a fetch call.** The Leptos panel has the same one — a `QueueIpc`
 * trait taken from context — so a host can back the panel with Tauri's `invoke`,
 * an HTTP API, or an in-process double for tests. Hard-coding `fetch` here would
 * make the Vue panel the only one of the two that cannot run inside a desktop
 * shell, and would make every component test need a network.
 */
export interface QueueTransport {
  /** A read. `query` values are serialised as search parameters; `undefined` is omitted. */
  get<T>(path: string, query?: QueryParams): Promise<T>
  /** A write. `body` is sent as JSON when present. */
  post<T>(path: string, body?: unknown): Promise<T>
}

/** What a route accepts in its query string. */
export type QueryParams = Record<string, string | number | boolean | undefined | null>

/** A request that did not succeed, carrying the status so a caller can branch on it. */
export class QueueError extends Error {
  constructor(
    readonly status: number,
    readonly method: string,
    readonly path: string,
  ) {
    super(`${method} ${path} failed with ${status}`)
    this.name = 'QueueError'
  }
}

/** The fetch implementation to use. Injected so tests need no network. */
export type FetchLike = (url: string, init?: RequestInit) => Promise<Response>

/**
 * The ordinary transport: a base URL and `fetch`.
 *
 * **`forge_jobs_api::build` is unauthenticated by its own documentation**, and many
 * of its routes mutate. `init` is where a host adds its session — a cookie via
 * `credentials`, or an `Authorization` header — because the panel must not invent
 * an auth scheme its host did not choose.
 */
export function httpTransport(
  baseUrl: string,
  fetchImpl: FetchLike = fetch,
  init: RequestInit = {},
): QueueTransport {
  const root = baseUrl.replace(/\/$/, '')

  async function send<T>(method: string, path: string, url: string, body?: unknown): Promise<T> {
    const response = await fetchImpl(url, {
      ...init,
      method,
      headers: {
        Accept: 'application/json',
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
        ...(init.headers ?? {}),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    })
    if (!response.ok) {
      throw new QueueError(response.status, method, path)
    }
    // A route that answers `()` sends no body. Calling `.json()` on that throws, and
    // an action that succeeded would be reported as failed.
    const text = await response.text()
    return (text === '' ? undefined : JSON.parse(text)) as T
  }

  return {
    get: (path, query) => send('GET', path, root + path + search(query)),
    post: (path, body) => send('POST', path, root + path, body),
  }
}

/** Query parameters, skipping the ones a caller left out. */
function search(query?: QueryParams): string {
  if (query === undefined) {
    return ''
  }
  const params = new URLSearchParams()
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== null) {
      params.set(key, String(value))
    }
  }
  const rendered = params.toString()
  return rendered === '' ? '' : `?${rendered}`
}

/** A path segment that may contain anything a job id can. */
export function segment(value: string): string {
  return encodeURIComponent(value)
}
