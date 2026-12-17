import { describe, expect, test } from 'bun:test'

import { createApiClient } from './client'
import { createTracer, SpanKind, traceparent } from './telemetry'

interface paths {
    '/api/things/{id}': {
        get: {
            parameters: { path: { id: string } }
            responses: { 200: { content: { 'application/json': { id: string } } } }
        }
    }
}

interface Span {
    traceId: string
    spanId: string
    parentSpanId: string
    name: string
    kind: number
    startTimeUnixNano: string
    endTimeUnixNano: string
    attributes: { key: string; value: Record<string, unknown> }[]
    status: { code: number }
    events: { name: string; attributes: { key: string; value: Record<string, unknown> }[] }[]
}

/** A tracer whose batches are kept rather than sent. */
function recordingTracer(options: { sample?: number } = {}) {
    const batches: { url: string; body: Record<string, unknown> }[] = []
    const tracer = createTracer({
        url: '/otlp/v1/traces',
        service: 'shop',
        version: '1.2.3',
        attributes: { 'deployment.environment.name': 'test' },
        sample: options.sample,
        send: (url, body) => batches.push({ url, body: JSON.parse(body) }),
    })
    const spans = (): Span[] => {
        tracer.flush()
        return batches.flatMap((batch) => {
            const resourceSpans = batch.body.resourceSpans as { scopeSpans: { spans: Span[] }[] }[]
            return resourceSpans.flatMap((r) => r.scopeSpans.flatMap((s) => s.spans))
        })
    }
    return { tracer, batches, spans }
}

const attribute = (span: Span | undefined, key: string) => span?.attributes.find((a) => a.key === key)?.value

function answering(status: number) {
    const seen: Request[] = []
    const fetch = (request: Request) => {
        seen.push(request)
        return Promise.resolve(new Response(JSON.stringify({ id: '1' }), { status, headers: { 'content-type': 'application/json' } }))
    }
    return { seen, fetch }
}

describe('createTracer', () => {
    test('sends nothing and adds no header when given nowhere to send', async () => {
        const tracer = createTracer({ service: 'shop' })
        expect(tracer.enabled).toBe(false)
        const { seen, fetch } = answering(200)
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch, tracer })
        await tracer.run('look', () => api.GET('/api/things/{id}', { params: { path: { id: '1' } } }))
        expect(seen[0]?.headers.has('traceparent')).toBe(false)
    })

    test("sends each API call's traceparent and records it as a client span", async () => {
        const { tracer, batches, spans } = recordingTracer()
        const { seen, fetch } = answering(200)
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch, tracer })
        await api.GET('/api/things/{id}', { params: { path: { id: '7' } } })

        const header = seen[0]?.headers.get('traceparent') ?? ''
        expect(header).toMatch(/^00-[0-9a-f]{32}-[0-9a-f]{16}-01$/)
        const [span] = spans()
        expect(batches[0]?.url).toBe('/otlp/v1/traces')
        expect(header).toBe(`00-${span?.traceId}-${span?.spanId}-01`)
        expect(span?.name).toBe('GET /api/things/{id}')
        expect(span?.kind).toBe(SpanKind.client)
        expect(span?.parentSpanId).toBe('')
        expect(span?.status.code).toBe(1)
        expect(attribute(span, 'url.path')).toEqual({ stringValue: '/api/things/7' })
        expect(attribute(span, 'http.response.status_code')).toEqual({ intValue: '200' })
        expect(BigInt(span?.endTimeUnixNano ?? 0) >= BigInt(span?.startTimeUnixNano ?? 1)).toBe(true)
    })

    test('describes the app on every batch', async () => {
        const { tracer, batches } = recordingTracer()
        tracer.start('a').end()
        tracer.flush()
        const resourceSpans = (batches[0]?.body.resourceSpans ?? []) as { resource: { attributes: { key: string; value: unknown }[] } }[]
        const resource = resourceSpans[0]?.resource
        const named = Object.fromEntries((resource?.attributes ?? []).map((a) => [a.key, a.value]))
        expect(named['service.name']).toEqual({ stringValue: 'shop' })
        expect(named['service.version']).toEqual({ stringValue: '1.2.3' })
        expect(named['deployment.environment.name']).toEqual({ stringValue: 'test' })
    })

    test("makes the API calls of an interaction its children, in the interaction's trace", async () => {
        const { tracer, spans } = recordingTracer()
        const { fetch } = answering(200)
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch, tracer })
        await tracer.run('place order', async () => {
            await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
            await api.GET('/api/things/{id}', { params: { path: { id: '2' } } })
        })
        await api.GET('/api/things/{id}', { params: { path: { id: '3' } } })

        const [first, second, interaction, after] = spans()
        expect(interaction?.name).toBe('place order')
        for (const call of [first, second]) {
            expect(call?.traceId).toBe(interaction?.traceId)
            expect(call?.parentSpanId).toBe(interaction?.spanId)
        }
        expect(after?.traceId).not.toBe(interaction?.traceId)
        expect(after?.parentSpanId).toBe('')
    })

    test('marks a failed interaction and a server error', async () => {
        const { tracer, spans } = recordingTracer()
        const { fetch } = answering(503)
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch, tracer })
        await expect(
            tracer.run('pay', async () => {
                await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
                throw new TypeError('no card')
            }),
        ).rejects.toThrow('no card')

        const [call, interaction] = spans()
        expect(call?.status.code).toBe(2)
        expect(interaction?.status.code).toBe(2)
        const exception = interaction?.events[0]
        expect(exception?.name).toBe('exception')
        expect(exception?.attributes.find((a) => a.key === 'exception.type')?.value).toEqual({ stringValue: 'TypeError' })
    })

    test('records uncaught errors and unhandled rejections until told to stop', () => {
        const { tracer, spans } = recordingTracer()
        const target = new EventTarget()
        const stop = tracer.watchErrors(target)
        target.dispatchEvent(Object.assign(new Event('error'), { error: new RangeError('off the map') }))
        target.dispatchEvent(Object.assign(new Event('unhandledrejection'), { reason: 'timed out' }))
        stop()
        target.dispatchEvent(Object.assign(new Event('error'), { error: new Error('not seen') }))

        const recorded = spans()
        expect(recorded.map((s) => s.name)).toEqual(['uncaught error', 'unhandled rejection'])
        expect(recorded.every((s) => s.status.code === 2)).toBe(true)
        expect(recorded[1]?.events[0]?.attributes).toEqual([{ key: 'exception.message', value: { stringValue: 'timed out' } }])
    })

    test('records no trace it does not sample, and says so downstream', async () => {
        const { tracer, spans } = recordingTracer({ sample: 0 })
        const { seen, fetch } = answering(200)
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch, tracer })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        expect(seen[0]?.headers.get('traceparent')).toMatch(/-00$/)
        expect(spans()).toEqual([])
    })
})

describe('traceparent', () => {
    test('writes the W3C header', () => {
        expect(traceparent({ traceId: 'a'.repeat(32), spanId: 'b'.repeat(16), sampled: true })).toBe(`00-${'a'.repeat(32)}-${'b'.repeat(16)}-01`)
        expect(traceparent({ traceId: 'a'.repeat(32), spanId: 'b'.repeat(16), sampled: false })).toMatch(/-00$/)
    })
})
