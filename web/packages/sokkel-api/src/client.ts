/**
 * A typed client for a sokkel server's API: openapi-fetch over the app's generated `paths`, with the
 * session's bearer token, a request id on every request, and failures read as problems.
 *
 * @module
 */
import createClient, { type Client, type Middleware } from 'openapi-fetch'

import { isProblem, type Problem, ProblemError, UNKNOWN_CODE, unknownProblem } from './problems'
import { type Tracer, traceMiddleware } from './telemetry'

/** The header that a request's id is sent in, unless the client names another. */
export const REQUEST_ID_HEADER = 'X-Request-Id'

/** How {@link createApiClient} reaches the server, and who asks. */
export interface ApiClientOptions {
    /** Where the API's paths start. The default is `''`, for the page's own origin. */
    baseUrl?: string
    /** The session's bearer token, read at each request. Null or undefined sends none. */
    token?: () => string | null | undefined
    /** Whether cookies go with requests (`fetch`'s `credentials`); `same-origin` by default. */
    credentials?: RequestCredentials
    /**
     * The id that each request is sent with, to match the server's logs with the app's. The default
     * is a random UUID. `false` sends none.
     */
    requestId?: false | (() => string)
    /** The header that the request id goes in. The default is {@link REQUEST_ID_HEADER}. */
    requestIdHeader?: string
    /**
     * Called when the server answers 401 to a request sent with a token, or to any request with
     * `cookieSession`. The session has then ended.
     */
    onUnauthorized?: (response: Response) => void
    /**
     * Says that the session is in a cookie that the server set, which the browser sends by itself.
     * A 401 to any request then means that the session ended, with a token or without. Off by
     * default.
     */
    cookieSession?: boolean
    /** Headers sent with every request. */
    headers?: HeadersInit
    /** The fetch to use. The default is the global one. */
    fetch?: (input: Request) => Promise<Response>
    /** Records each request as a span and sends its `traceparent` ({@link traceMiddleware}); none by default. */
    tracer?: Tracer
}

/**
 * A new request id: a random UUID (version 4). It is made from `crypto.getRandomValues`. A page
 * served over plain HTTP from another host (such as to a phone on the LAN) has that function, but
 * does not have `crypto.randomUUID`.
 */
export function newRequestId(): string {
    const bytes = crypto.getRandomValues(new Uint8Array(16))
    bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x40
    bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80
    const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('')
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

/**
 * The middleware that signs requests with the token, gives each an id, and reports a 401. It is for
 * an app that builds its own openapi-fetch client. {@link createApiClient} adds it for you.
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
 * An openapi-fetch client typed by the app's generated `paths` (from `openapi-typescript`). It has
 * {@link sessionMiddleware}, and also {@link traceMiddleware} when a tracer is given.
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

/** The parts of an openapi-fetch result that {@link unwrap} reads. */
export interface FetchResult<T> {
    data?: T
    error?: unknown
    response: Response
}

/**
 * The problem in a failed openapi-fetch result. It is the body when that is a problem. If not, it
 * is {@link unknownProblem} for the response's status.
 */
export function problemIn<Code extends string = string>(result: FetchResult<unknown>): Problem<Code | typeof UNKNOWN_CODE> {
    if (isProblem(result.error)) return result.error as Problem<Code>
    return unknownProblem(result.response.status, result.response.statusText)
}

/**
 * The data of an openapi-fetch result, or a thrown {@link ProblemError} with the server's problem.
 * `message` chooses the words of the error, such as a translation of its code. Without it, the
 * words are the problem's `detail`. A success with no body (204) gives `undefined`.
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
