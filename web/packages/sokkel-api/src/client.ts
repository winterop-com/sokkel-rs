/**
 * A typed client for a sokkel server's API: openapi-fetch over the app's generated `paths`, with the
 * session's bearer token, a request id on every request, and failures read as problems.
 *
 * @module
 */
import createClient, { type Client, type Middleware } from 'openapi-fetch'

import { isProblem, type Problem, ProblemError, UNKNOWN_CODE, unknownProblem } from './problems'
import { type Tracer, traceMiddleware } from './telemetry'

/** The header a request's id is sent in, unless the client names another. */
export const REQUEST_ID_HEADER = 'X-Request-Id'

/** How {@link createApiClient} reaches the server and says who is asking. */
export interface ApiClientOptions {
    /** Where the API's paths start; `''` for the page's own origin, the default. */
    baseUrl?: string
    /** The session's bearer token, read at each request; null or undefined sends none. */
    token?: () => string | null | undefined
    /** Whether cookies go with requests (`fetch`'s `credentials`); `same-origin` by default. */
    credentials?: RequestCredentials
    /**
     * The id each request is sent with, so the server's logs and the app's can be matched. A random
     * UUID by default; `false` sends none.
     */
    requestId?: false | (() => string)
    /** The header the request id goes in; {@link REQUEST_ID_HEADER} by default. */
    requestIdHeader?: string
    /**
     * Called when the server answers 401 to a request sent with a token, or to any request with
     * `cookieSession`: the session has ended.
     */
    onUnauthorized?: (response: Response) => void
    /**
     * The session rides on a cookie the server set, which the browser sends by itself: a 401 to any
     * request then means it ended, token or none. Off by default.
     */
    cookieSession?: boolean
    /** Headers sent with every request. */
    headers?: HeadersInit
    /** The fetch to use; the global one by default. */
    fetch?: (input: Request) => Promise<Response>
    /** Records each request as a span and sends its `traceparent` ({@link traceMiddleware}); none by default. */
    tracer?: Tracer
}

/**
 * A new request id: a random UUID (version 4). Made from `crypto.getRandomValues`, which, unlike
 * `crypto.randomUUID`, a page served over plain HTTP from another host (a phone on the LAN) has too.
 */
export function newRequestId(): string {
    const bytes = crypto.getRandomValues(new Uint8Array(16))
    bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x40
    bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80
    const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('')
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

/**
 * The middleware that signs requests with the token, gives each an id, and reports a 401, for an app
 * that builds its own openapi-fetch client. {@link createApiClient} adds it for you.
 *
 * @example
 * ```ts
 * const api = createClient<paths>({ baseUrl: '' })
 * api.use(sessionMiddleware({ token: () => store.get()?.token }))
 * ```
 */
export function sessionMiddleware(
    options: Pick<ApiClientOptions, 'token' | 'requestId' | 'requestIdHeader' | 'onUnauthorized' | 'cookieSession'>,
): Middleware {
    const requestId = options.requestId === undefined ? newRequestId : options.requestId
    const header = options.requestIdHeader ?? REQUEST_ID_HEADER
    return {
        onRequest({ request }) {
            const token = options.token?.()
            if (token !== null && token !== undefined) request.headers.set('Authorization', `Bearer ${token}`)
            if (requestId !== false && !request.headers.has(header)) request.headers.set(header, requestId())
            return request
        },
        onResponse({ request, response }) {
            if (response.status === 401 && (options.cookieSession === true || request.headers.has('Authorization'))) {
                options.onUnauthorized?.(response)
            }
            return response
        },
    }
}

/**
 * An openapi-fetch client typed by the app's generated `paths` (from `openapi-typescript`), with
 * {@link sessionMiddleware} in place, and {@link traceMiddleware} when given a tracer.
 *
 * @example
 * ```ts
 * import type { paths } from './schema'
 *
 * const api = createApiClient<paths>({ token: () => sessions.get()?.token, onUnauthorized: () => sessions.set(null) })
 * const order = unwrap(await api.GET('/api/orders/{id}', { params: { path: { id } } }))
 * ```
 */
export function createApiClient<Paths extends object>(options: ApiClientOptions = {}): Client<Paths> {
    const client = createClient<Paths>({
        baseUrl: options.baseUrl ?? '',
        credentials: options.credentials ?? 'same-origin',
        headers: options.headers,
        fetch: options.fetch,
    })
    client.use(sessionMiddleware(options))
    if (options.tracer) client.use(traceMiddleware(options.tracer))
    return client
}

/** The parts of an openapi-fetch result {@link unwrap} reads. */
export interface FetchResult<T> {
    data?: T
    error?: unknown
    response: Response
}

/**
 * The problem in a failed openapi-fetch result: the body when it is one, or else {@link unknownProblem}
 * for the response's status.
 */
export function problemIn<Code extends string = string>(result: FetchResult<unknown>): Problem<Code | typeof UNKNOWN_CODE> {
    if (isProblem(result.error)) return result.error as Problem<Code>
    return unknownProblem(result.response.status, result.response.statusText)
}

/**
 * The data of an openapi-fetch result, or a thrown {@link ProblemError} with the server's problem.
 * `message` picks the words the error carries, such as a translation of its code; the problem's
 * `detail` otherwise. A success with no body (204) gives `undefined`.
 *
 * @example
 * ```ts
 * const trip = unwrap(await api.GET('/api/orders/{id}', { params: { path: { id } } }), say)
 * ```
 */
export function unwrap<T, Code extends string = string>(result: FetchResult<T>, message?: (problem: Problem<Code | typeof UNKNOWN_CODE>) => string): T {
    if (result.error !== undefined || !result.response.ok) {
        const problem = problemIn<Code>(result)
        throw new ProblemError<Code>(problem, message?.(problem) ?? problem.detail)
    }
    return result.data as T
}
