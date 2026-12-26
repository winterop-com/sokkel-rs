/**
 * The sign-out, on the real client of this package. A test run has no page, so the test gives the
 * client what a page has: a storage, an origin for the paths of the API, and a server that answers.
 */
import { beforeEach, expect, test } from 'bun:test'

const kept = new Map<string, string>()
const page = globalThis as unknown as { localStorage: unknown; Request: unknown; fetch: unknown }
page.localStorage = {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
    removeItem: (key: string) => void kept.delete(key),
}
// A page gives a path such as `/api/me` its own origin.
const PageRequest = globalThis.Request
page.Request = class extends PageRequest {
    constructor(input: RequestInfo | URL, init?: RequestInit) {
        super(typeof input === 'string' && input.startsWith('/') ? `http://app.test${input}` : input, init)
    }
}
// A browser lists the languages of its reader.
Object.defineProperty(globalThis.navigator, 'languages', { value: ['en-US'], configurable: true })
/** What the server answers to the next request. */
let answer: () => Promise<Response>
page.fetch = () => answer()

// The client reads the page when its module loads, so the module loads after the page is there.
const { ApiError, getSession, setSession, signOut } = await import('./index')

const me = { id: '0198c0de-0000-7000-8000-000000000001', email: 'ada@example.org', roles: ['member'] }

/** A refusal as the server writes it. */
function refusal(status: number, code: string): Response {
    return new Response(JSON.stringify({ type: 'about:blank', title: code, status, code, detail: code }), {
        status,
        headers: { 'content-type': 'application/problem+json' },
    })
}

beforeEach(() => setSession({ me }))

test('a sign-out that the server confirms ends the session of the page', async () => {
    answer = async () => new Response(null, { status: 204 })
    await signOut()
    expect(getSession()).toBeNull()
})

test('a session that the server does not know is over', async () => {
    answer = async () => refusal(401, 'unauthorized')
    await signOut()
    expect(getSession()).toBeNull()
})

test('a sign-out that the server refuses keeps the session and throws', async () => {
    answer = async () => refusal(500, 'internal')
    await expect(signOut()).rejects.toBeInstanceOf(ApiError)
    expect(getSession()).toEqual({ me })
})

test('a sign-out that does not reach the server keeps the session and throws', async () => {
    answer = async () => {
        throw new TypeError('Failed to fetch')
    }
    await expect(signOut()).rejects.toBeInstanceOf(TypeError)
    expect(getSession()).toEqual({ me })
})
