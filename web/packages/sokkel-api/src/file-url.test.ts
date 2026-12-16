import { describe, expect, test } from 'bun:test'

import { createApiClient } from './client'
import { type FileUrl, fileFor, loadFileUrl, type ObjectUrls } from './file-url'
import { ProblemError } from './problems'

/** The app's paths do not matter to the hook: a file's path is the one the server gave. */
type paths = Record<string, never>

/** Object URLs that are counted rather than made. */
function counted() {
    const made: Blob[] = []
    const revoked: string[] = []
    const objects: ObjectUrls = {
        create: (blob) => {
            made.push(blob)
            return `blob:test/${made.length}`
        },
        revoke: (url) => revoked.push(url),
    }
    return { made, revoked, objects }
}

/** A fetch that keeps each request and answers when `answer` is called, or rejects as the real one does when aborted. */
function held() {
    const seen: Request[] = []
    let answer: (response: Response) => void = () => {}
    const fetch = (request: Request) => {
        seen.push(request)
        return new Promise<Response>((resolve, reject) => {
            answer = resolve
            request.signal.addEventListener('abort', () => reject(new DOMException('The operation was aborted.', 'AbortError')))
        })
    }
    return { seen, fetch, answer: (response: Response) => answer(response) }
}

/** Lets the awaits behind a fetch run. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

const png = () => new Response(new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' }), { status: 200, headers: { 'content-type': 'image/png' } })

describe('loadFileUrl', () => {
    test('fetches the file with the token and gives its object URL', async () => {
        const { seen, fetch, answer } = held()
        const { made, objects } = counted()
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', token: () => 'secret', fetch })
        const shown: FileUrl[] = []
        loadFileUrl(api, '/api/files/f-1', (file) => shown.push(file), {}, objects)
        await settle()
        expect(seen[0]?.url).toBe('http://api.test/api/files/f-1')
        expect(seen[0]?.headers.get('Authorization')).toBe('Bearer secret')
        expect(shown).toEqual([])
        answer(png())
        await settle()
        expect(shown).toEqual([{ url: 'blob:test/1', loading: false, error: null }])
        expect(made[0]?.type).toBe('image/png')
        expect(made[0]?.size).toBe(4)
    })

    test('revokes the URL when stopped', async () => {
        const { fetch, answer } = held()
        const { revoked, objects } = counted()
        const stop = loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch }), '/api/files/f-1', () => {}, {}, objects)
        await settle()
        answer(png())
        await settle()
        expect(revoked).toEqual([])
        stop()
        expect(revoked).toEqual(['blob:test/1'])
        stop()
        expect(revoked).toEqual(['blob:test/1'])
    })

    test('aborts a fetch under way when stopped, and shows nothing after', async () => {
        const { seen, fetch } = held()
        const { made, revoked, objects } = counted()
        const shown: FileUrl[] = []
        const stop = loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch }), '/api/files/f-1', (file) => shown.push(file), {}, objects)
        await settle()
        expect(seen[0]?.signal.aborted).toBe(false)
        stop()
        await settle()
        expect(seen[0]?.signal.aborted).toBe(true)
        expect(shown).toEqual([])
        expect(made).toEqual([])
        expect(revoked).toEqual([])
    })

    test('drops a file that comes after it was stopped', async () => {
        const { made, objects } = counted()
        const shown: FileUrl[] = []
        let answer: (response: Response) => void = () => {}
        // A fetch that ignores the signal and answers anyway.
        const fetch = () => new Promise<Response>((resolve) => (answer = resolve))
        const stop = loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch }), '/api/files/f-1', (file) => shown.push(file), {}, objects)
        await settle()
        stop()
        answer(png())
        await settle()
        expect(shown).toEqual([])
        expect(made).toEqual([])
    })

    test('gives a refusal as a ProblemError, with the words asked for, and reports a 401', async () => {
        const { fetch, answer } = held()
        let ended = 0
        const api = createApiClient<paths>({ baseUrl: 'http://api.test', token: () => 'old', onUnauthorized: () => (ended += 1), fetch })
        const shown: FileUrl[] = []
        loadFileUrl(api, '/api/files/f-1', (file) => shown.push(file), { message: (problem) => `said: ${problem.code}` }, counted().objects)
        await settle()
        answer(
            new Response(JSON.stringify({ type: 'about:blank', title: 'Unauthorized', status: 401, detail: 'Sign in.', code: 'unauthorized' }), {
                status: 401,
                headers: { 'content-type': 'application/problem+json' },
            }),
        )
        await settle()
        const error = shown[0]?.error
        expect(shown[0]?.url).toBeNull()
        expect(shown[0]?.loading).toBe(false)
        expect(error).toBeInstanceOf(ProblemError)
        expect((error as ProblemError).code).toBe('unauthorized')
        expect(error?.message).toBe('said: unauthorized')
        expect(ended).toBe(1)
    })

    test('gives a failure that is not a problem the code unknown', async () => {
        const { fetch, answer } = held()
        const shown: FileUrl[] = []
        loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch }), '/api/files/f-1', (file) => shown.push(file), {}, counted().objects)
        await settle()
        answer(new Response('<html>Bad Gateway</html>', { status: 502, statusText: 'Bad Gateway', headers: { 'content-type': 'text/html' } }))
        await settle()
        const error = shown[0]?.error
        expect(error).toBeInstanceOf(ProblemError)
        expect((error as ProblemError).code).toBe('unknown')
        expect((error as ProblemError).status).toBe(502)
    })

    test("gives the fetch's own error when the server cannot be reached", async () => {
        const fetch = () => Promise.reject(new TypeError('Failed to fetch'))
        const shown: FileUrl[] = []
        loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch }), '/api/files/f-1', (file) => shown.push(file), {}, counted().objects)
        await settle()
        expect(shown[0]?.error).toBeInstanceOf(TypeError)
        expect(shown[0]?.error?.message).toBe('Failed to fetch')
    })

    test('gives an empty file for a success with no body', async () => {
        const { made, objects } = counted()
        const shown: FileUrl[] = []
        loadFileUrl(createApiClient<paths>({ baseUrl: 'http://api.test', fetch: () => Promise.resolve(new Response(null, { status: 204 })) }), '/api/files/f-1', (file) => shown.push(file), {}, objects)
        await settle()
        expect(shown).toEqual([{ url: 'blob:test/1', loading: false, error: null }])
        expect(made[0]?.size).toBe(0)
    })
})

describe('fileFor', () => {
    const api = createApiClient<paths>({ baseUrl: 'http://api.test' })
    const file: FileUrl = { url: 'blob:test/1', loading: false, error: null }

    test('gives no file and no load for no path', () => {
        expect(fileFor(null, api, null)).toEqual({ url: null, loading: false, error: null })
        expect(fileFor({ api, path: '/api/files/f-1', file }, api, null)).toEqual({ url: null, loading: false, error: null })
    })

    test('is loading until the file for this path has come', () => {
        expect(fileFor(null, api, '/api/files/f-1')).toEqual({ url: null, loading: true, error: null })
        expect(fileFor({ api, path: '/api/files/f-1', file }, api, '/api/files/f-1')).toBe(file)
    })

    test("never hands out another path's or another client's file", () => {
        const loaded = { api, path: '/api/files/f-1', file }
        expect(fileFor(loaded, api, '/api/files/f-2')).toEqual({ url: null, loading: true, error: null })
        expect(fileFor(loaded, createApiClient<paths>({ baseUrl: 'http://api.test' }), '/api/files/f-1')).toEqual({ url: null, loading: true, error: null })
    })
})
