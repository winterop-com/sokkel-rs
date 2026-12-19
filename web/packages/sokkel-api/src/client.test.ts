import { describe, expect, test } from 'bun:test'

import { createApiClient, newRequestId, REQUEST_ID_HEADER, unwrap } from './client'
import { ProblemError } from './problems'

/** A tiny API, in the shape openapi-typescript generates. */
interface paths {
    '/api/things/{id}': {
        get: {
            parameters: { path: { id: string } }
            responses: {
                200: { content: { 'application/json': { id: string; name: string } } }
                404: { content: { 'application/problem+json': { type: string; title: string; status: number; detail: string; code: string } } }
            }
        }
    }
    '/api/things': {
        delete: {
            responses: { 204: { content?: never } }
        }
    }
}

/** A fetch that keeps each request and answers with `reply`. */
function recording(reply: (request: Request) => Response) {
    const seen: Request[] = []
    const fetch = (request: Request) => {
        seen.push(request)
        return Promise.resolve(reply(request))
    }
    return { seen, fetch }
}

const json = (status: number, body: unknown, type = 'application/json') => new Response(JSON.stringify(body), { status, headers: { 'content-type': type } })

describe('createApiClient', () => {
    test('sends the token and a fresh request id with each request', async () => {
        const { seen, fetch } = recording(() => json(200, { id: '1', name: 'one' }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', token: () => 'secret', fetch })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        await api.GET('/api/things/{id}', { params: { path: { id: '2' } } })
        const [first, second] = seen
        expect(first?.url).toBe('http://api.test/api/things/1')
        expect(first?.headers.get('Authorization')).toBe('Bearer secret')
        expect(first?.headers.get(REQUEST_ID_HEADER)).toMatch(/^[0-9a-f-]{36}$/)
        expect(second?.headers.get(REQUEST_ID_HEADER)).not.toBe(first?.headers.get(REQUEST_ID_HEADER))
    })

    test('sends no token when there is none, and the request id where it is asked for', async () => {
        const { seen, fetch } = recording(() => json(200, { id: '1', name: 'one' }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', token: () => null, requestId: () => 'r-1', requestIdHeader: 'X-Correlation-Id', fetch })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        expect(seen[0]?.headers.has('Authorization')).toBe(false)
        expect(seen[0]?.headers.get('X-Correlation-Id')).toBe('r-1')
        expect(seen[0]?.headers.has(REQUEST_ID_HEADER)).toBe(false)
    })

    test('sends no request id when turned off', async () => {
        const { seen, fetch } = recording(() => json(200, { id: '1', name: 'one' }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', requestId: false, fetch })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        expect(seen[0]?.headers.has(REQUEST_ID_HEADER)).toBe(false)
    })

    test('reports a 401 to a request sent with a token, not to one sent without', async () => {
        const { fetch } = recording(() => json(401, { type: 'about:blank', title: 'Unauthorized', status: 401, detail: 'Sign in.', code: 'unauthorized' }))
        let token: string | null = 'old'
        let ended = 0
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', token: () => token, onUnauthorized: () => (ended += 1), fetch })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        token = null
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        expect(ended).toBe(1)
    })

    test('with a session in a cookie, reports a 401 to any request and sends the headers asked for', async () => {
        const { seen, fetch } = recording(() => json(401, { type: 'about:blank', title: 'Unauthorized', status: 401, detail: 'Sign in.', code: 'unauthorized' }))
        let ended = 0
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', cookieSession: true, headers: { 'X-App': 'admin' }, onUnauthorized: () => (ended += 1), fetch })
        await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        expect(ended).toBe(1)
        expect(seen[0]?.headers.has('Authorization')).toBe(false)
        expect(seen[0]?.headers.get('X-App')).toBe('admin')
    })
})

describe('newRequestId', () => {
    test('is a version 4 UUID, new each time', () => {
        const ids = new Set(Array.from({ length: 100 }, newRequestId))
        expect(ids.size).toBe(100)
        for (const id of ids) expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
    })
})

describe('unwrap', () => {
    test('gives the data of a success', async () => {
        const { fetch } = recording(() => json(200, { id: '1', name: 'one' }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch })
        expect(unwrap(await api.GET('/api/things/{id}', { params: { path: { id: '1' } } }))).toEqual({ id: '1', name: 'one' })
    })

    test('gives undefined for a success with no body', async () => {
        const { fetch } = recording(() => new Response(null, { status: 204 }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch })
        expect(unwrap(await api.DELETE('/api/things'))).toBeUndefined()
    })

    test('throws the problem, in the words asked for', async () => {
        const problem = { type: 'about:blank', title: 'Not Found', status: 404, detail: 'No such thing.', code: 'not_found' }
        const { fetch } = recording(() => json(404, problem, 'application/problem+json'))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch })
        const result = await api.GET('/api/things/{id}', { params: { path: { id: '9' } } })
        expect(() => unwrap(result)).toThrow(new ProblemError(problem))
        expect(() => unwrap(result, (p) => `[${p.code}]`)).toThrow('[not_found]')
    })

    test('throws an unknown problem for a failure that is not one', async () => {
        const { fetch } = recording(() => new Response('<h1>Bad Gateway</h1>', { status: 502, statusText: 'Bad Gateway', headers: { 'content-type': 'text/html' } }))
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', fetch })
        const result = await api.GET('/api/things/{id}', { params: { path: { id: '1' } } })
        let thrown: unknown
        try {
            unwrap(result)
        } catch (error) {
            thrown = error
        }
        expect(thrown).toBeInstanceOf(ProblemError)
        expect([(thrown as ProblemError).code, (thrown as ProblemError).status, (thrown as Error).message]).toEqual(['unknown', 502, 'The server answered 502.'])
    })
})
