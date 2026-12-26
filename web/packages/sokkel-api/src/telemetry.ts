/**
 * Telemetry from the browser: spans for the page's load, its errors, the person's interactions and
 * every API call, sent as OpenTelemetry traces (OTLP over HTTP, JSON), with a W3C `traceparent` on
 * each API call so the server's work for it joins the same trace.
 *
 * Off unless given somewhere to send: with no `url`, the tracer records nothing and the API calls
 * carry no `traceparent`. The `url` is best on the page's own origin (`/otlp/v1/traces`), passed
 * on to the collector by whatever serves the app, as `/api` is passed to the server: the browser
 * then needs no CORS answer, and the collector's credentials stay with the web server, never in
 * the page.
 *
 * @module
 */
import type { Middleware } from 'openapi-fetch'

/** An attribute's value, of a type that OpenTelemetry allows. */
export type AttributeValue = string | number | boolean

/** Attributes by name, such as `{ 'http.request.method': 'GET' }`. */
export type Attributes = Record<string, AttributeValue>

/** The place of a span in its trace: the trace's id and its own, as lowercase hex. */
export interface SpanContext {
    /** 32 hex digits, the same for every span of the trace. */
    traceId: string
    /** 16 hex digits, this span's own. */
    spanId: string
    /** Whether the trace is recorded and sent. */
    sampled: boolean
}

/** What a span is, as OpenTelemetry numbers it. */
export const SpanKind = { internal: 1, server: 2, client: 3 } as const

/** A span that started and did not end yet. */
export interface ActiveSpan {
    /** Its place in the trace, for a `traceparent` or a child span. */
    readonly context: SpanContext
    /** Set an attribute. It replaces one of the same name. */
    setAttribute(name: string, value: AttributeValue): void
    /** Record `error` on the span as an `exception` event, and mark the span as failed. */
    recordError(error: unknown): void
    /**
     * End the span now. It is failed if an error was recorded or `failed` says so. If not, it is
     * ok. Only the first call counts.
     */
    end(failed?: boolean): void
}

/** How {@link createTracer} sends and describes what it records. */
export interface TracerOptions {
    /**
     * Where to send the spans: an OTLP/HTTP traces endpoint that takes JSON. With none (the
     * default), nothing is recorded.
     */
    url?: string | null
    /** The app's name, sent as `service.name`. */
    service: string
    /** The app's version, sent as `service.version`. */
    version?: string
    /** More attributes of the app, sent with every span, such as `{ 'deployment.environment.name': 'staging' }`. */
    attributes?: Attributes
    /** The share of traces that are recorded, from 0 to 1. The default is all of them. */
    sample?: number
    /** Milliseconds between sends while spans wait. The default is 5000. */
    every?: number
    /**
     * Sends one batch's JSON. The default is a `fetch` with `keepalive`, so that a batch sent as
     * the page closes still goes.
     */
    send?: (url: string, body: string) => void
}

/** Records spans and sends them in batches. */
export interface Tracer {
    /** Whether it records anything. False when it has nowhere to send. */
    readonly enabled: boolean
    /**
     * Start a span. It is a child of `parent`, or else of the interaction in progress
     * ({@link Tracer.run}). If there is none, it starts a new trace.
     */
    start(name: string, options?: { kind?: number; attributes?: Attributes; parent?: SpanContext }): ActiveSpan
    /**
     * Run `work` as an interaction named `name` (a tap, a submit). Its span is the parent of the
     * API calls made until `work` settles. Thus they and the server's work for them are one trace.
     * Browsers have no async context, so two interactions at the same time share the span of the
     * later one.
     */
    run<T>(name: string, work: () => Promise<T> | T, attributes?: Attributes): Promise<T>
    /** Record the page's load, from the browser's navigation timing, once it has loaded. */
    pageLoad(): void
    /**
     * Record each uncaught error and unhandled rejection on `target` (the window by default).
     * Returns a function that stops it.
     */
    watchErrors(target?: EventTarget): () => void
    /** Send now what waits. */
    flush(): void
}

/** The most spans held for sending; more are dropped until a send makes room. */
const MOST_HELD = 2048
/** The most spans in one send, so a batch sent as the page closes stays under `keepalive`'s 64 KiB. */
const MOST_SENT = 64
/** The scope the spans are recorded in. */
const SCOPE = '@winterop-com/sokkel-api'

function hex(bytes: number): string {
    const random = crypto.getRandomValues(new Uint8Array(bytes))
    // An id of all zeros is invalid; one in 2^64 or more, so set a bit rather than draw again.
    random[bytes - 1] = (random[bytes - 1] ?? 0) | 1
    return Array.from(random, (byte) => byte.toString(16).padStart(2, '0')).join('')
}

/** The W3C `traceparent` header for a span: `00-<trace id>-<span id>-<flags>`. */
export function traceparent(context: SpanContext): string {
    return `00-${context.traceId}-${context.spanId}-${context.sampled ? '01' : '00'}`
}

/** Milliseconds since the epoch, to the microsecond, as OTLP's nanoseconds (a decimal string). */
function nanos(ms: number): string {
    const whole = Math.floor(ms)
    return (BigInt(whole) * 1_000_000n + BigInt(Math.round((ms - whole) * 1_000_000))).toString()
}

/** The time now, in milliseconds since the epoch, as precise as the page's clock. */
function now(): number {
    return performance.timeOrigin + performance.now()
}

interface OtlpAttribute {
    key: string
    value: { stringValue: string } | { boolValue: boolean } | { intValue: string } | { doubleValue: number }
}

function otlpAttributes(attributes: Attributes): OtlpAttribute[] {
    return Object.entries(attributes).map(([key, value]) => {
        if (typeof value === 'boolean') return { key, value: { boolValue: value } }
        if (typeof value === 'number') return { key, value: Number.isInteger(value) ? { intValue: String(value) } : { doubleValue: value } }
        return { key, value: { stringValue: value } }
    })
}

interface Recorded {
    traceId: string
    spanId: string
    parentSpanId: string
    name: string
    kind: number
    startTimeUnixNano: string
    endTimeUnixNano: string
    attributes: OtlpAttribute[]
    status: { code: number }
    events: { timeUnixNano: string; name: string; attributes: OtlpAttribute[] }[]
}

function errorAttributes(error: unknown): Attributes {
    if (error instanceof Error) {
        const attributes: Attributes = { 'exception.type': error.name, 'exception.message': error.message }
        if (error.stack) attributes['exception.stacktrace'] = error.stack
        return attributes
    }
    return { 'exception.message': String(error) }
}

function sendWithFetch(url: string, body: string): void {
    fetch(url, { method: 'POST', body, headers: { 'Content-Type': 'application/json' }, keepalive: true }).catch(() => {
        // Telemetry that cannot be sent is dropped: it must never fail the app.
    })
}

const noSpan: ActiveSpan = {
    context: { traceId: '0'.repeat(32), spanId: '0'.repeat(16), sampled: false },
    setAttribute() {},
    recordError() {},
    end() {},
}

/**
 * A tracer that sends to `options.url`, or one that records nothing when it is unset.
 *
 * @example
 * ```ts
 * const tracer = createTracer({ url: import.meta.env.VITE_OTLP_TRACES_URL, service: 'shop', version: '1.4.0' })
 * tracer.pageLoad()
 * tracer.watchErrors()
 * const api = createApiClient<paths>({ tracer })
 * button.onclick = () => tracer.run('place order', () => api.POST('/api/orders', { body }))
 * ```
 */
export function createTracer(options: TracerOptions): Tracer {
    const url = options.url || null
    if (url === null) {
        return {
            enabled: false,
            start: () => noSpan,
            run: async (_name, work) => work(),
            pageLoad() {},
            watchErrors: () => () => {},
            flush() {},
        }
    }
    const send = options.send ?? sendWithFetch
    const sample = options.sample ?? 1
    const resource = otlpAttributes({
        'service.name': options.service,
        ...(options.version === undefined ? {} : { 'service.version': options.version }),
        'telemetry.sdk.language': 'webjs',
        ...options.attributes,
    })
    const held: Recorded[] = []
    let current: SpanContext | null = null
    let timer: ReturnType<typeof setTimeout> | null = null

    function flush(): void {
        if (timer !== null) {
            clearTimeout(timer)
            timer = null
        }
        while (held.length > 0) {
            const spans = held.splice(0, MOST_SENT)
            send(url as string, JSON.stringify({ resourceSpans: [{ resource: { attributes: resource }, scopeSpans: [{ scope: { name: SCOPE }, spans }] }] }))
        }
    }

    function keep(span: Recorded): void {
        if (held.length >= MOST_HELD) return
        held.push(span)
        timer ??= setTimeout(flush, options.every ?? 5000)
    }

    /** Begin a span; `at` and `endAt` set its times for one recorded after the fact. */
    function start(name: string, startOptions: { kind?: number; attributes?: Attributes; parent?: SpanContext; at?: number; endAt?: number } = {}): ActiveSpan {
        const parent = startOptions.parent ?? current
        const context: SpanContext = {
            traceId: parent?.traceId ?? hex(16),
            spanId: hex(8),
            sampled: parent ? parent.sampled : Math.random() < sample,
        }
        const attributes: Attributes = { ...startOptions.attributes }
        const events: Recorded['events'] = []
        const began = startOptions.at ?? now()
        let failed = false
        let ended = false
        return {
            context,
            setAttribute(key, value) {
                attributes[key] = value
            },
            recordError(error) {
                failed = true
                events.push({ timeUnixNano: nanos(now()), name: 'exception', attributes: otlpAttributes(errorAttributes(error)) })
            },
            end(endFailed = false) {
                if (ended) return
                ended = true
                if (!context.sampled) return
                keep({
                    traceId: context.traceId,
                    spanId: context.spanId,
                    parentSpanId: parent?.spanId ?? '',
                    name,
                    kind: startOptions.kind ?? SpanKind.internal,
                    startTimeUnixNano: nanos(began),
                    endTimeUnixNano: nanos(Math.max(began, startOptions.endAt ?? now())),
                    attributes: otlpAttributes(attributes),
                    status: { code: failed || endFailed ? 2 : 1 },
                    events,
                })
            },
        }
    }

    function pageLoad(): void {
        const record = () => {
            const entry = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined
            if (!entry) return
            start('page load', {
                at: performance.timeOrigin + entry.startTime,
                endAt: performance.timeOrigin + entry.loadEventEnd,
                attributes: {
                    'url.path': location.pathname,
                    'page.dom_interactive_ms': Math.round(entry.domInteractive - entry.startTime),
                    'page.dom_content_loaded_ms': Math.round(entry.domContentLoadedEventEnd - entry.startTime),
                },
            }).end()
        }
        if (document.readyState === 'complete') setTimeout(record, 0)
        else addEventListener('load', () => setTimeout(record, 0), { once: true })
    }

    function watchErrors(target: EventTarget = globalThis): () => void {
        const onError = (event: Event) => {
            const span = start('uncaught error')
            span.recordError((event as ErrorEvent).error ?? (event as ErrorEvent).message)
            span.end()
        }
        const onRejection = (event: Event) => {
            const span = start('unhandled rejection')
            span.recordError((event as PromiseRejectionEvent).reason)
            span.end()
        }
        target.addEventListener('error', onError)
        target.addEventListener('unhandledrejection', onRejection)
        return () => {
            target.removeEventListener('error', onError)
            target.removeEventListener('unhandledrejection', onRejection)
        }
    }

    if (typeof addEventListener === 'function') {
        // What waits goes as the page is hidden or closed, while it still can.
        addEventListener('pagehide', flush)
        addEventListener('visibilitychange', () => {
            if (typeof document !== 'undefined' && document.visibilityState === 'hidden') flush()
        })
    }

    return {
        enabled: true,
        start: (name, startOptions) => start(name, startOptions),
        async run(name, work, attributes) {
            const span = start(name, { attributes })
            const before = current
            current = span.context
            try {
                return await work()
            } catch (error) {
                span.recordError(error)
                throw error
            } finally {
                if (current === span.context) current = before
                span.end()
            }
        },
        pageLoad,
        watchErrors,
        flush,
    }
}

/**
 * The middleware that records each API call as a client span and sends its `traceparent`. It is for
 * an app that builds its own openapi-fetch client. {@link createApiClient} adds it when a tracer is
 * given. A tracer that records nothing adds no header.
 */
export function traceMiddleware(tracer: Tracer): Middleware {
    const spans = new Map<string, ActiveSpan>()
    return {
        onRequest({ request, schemaPath, id }) {
            if (!tracer.enabled) return request
            const span = tracer.start(`${request.method} ${schemaPath}`, {
                kind: SpanKind.client,
                attributes: { 'http.request.method': request.method, 'url.template': schemaPath, 'url.path': new URL(request.url, 'http://x').pathname },
            })
            spans.set(id, span)
            request.headers.set('traceparent', traceparent(span.context))
            return request
        },
        onResponse({ response, id }) {
            const span = spans.get(id)
            if (span) {
                spans.delete(id)
                span.setAttribute('http.response.status_code', response.status)
                span.end(response.status >= 500)
            }
            return response
        },
        onError({ error, id }) {
            const span = spans.get(id)
            if (span) {
                spans.delete(id)
                span.recordError(error)
                span.end(true)
            }
        },
    }
}
