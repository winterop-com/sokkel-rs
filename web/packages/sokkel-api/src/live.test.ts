import { afterEach, beforeEach, describe, expect, jest, test } from 'bun:test'

import { backoff, connectLive, type LiveOptions, type LiveSocket, type LiveStatus } from './live'

type In = { type: 'ready'; account_id: string } | { type: 'error'; code: string; message: string } | { type: 'news'; text: string }
type Out = { type: 'auth'; token: string } | { type: 'ping' } | { type: 'join'; topic: string } | { type: 'leave'; topic: string }

/** A socket the test drives by hand: it opens, answers and drops when told. */
class FakeSocket implements LiveSocket {
    readyState = 0
    sent: unknown[] = []
    closed = false
    onopen: ((event: unknown) => void) | null = null
    onmessage: ((event: { data: unknown }) => void) | null = null
    onclose: ((event: unknown) => void) | null = null
    onerror: ((event: unknown) => void) | null = null

    constructor(readonly url: string) {}

    send(data: string) {
        this.sent.push(JSON.parse(data))
    }

    close() {
        if (this.closed) return
        this.closed = true
        this.readyState = 3
        this.onclose?.({})
    }

    /** The server accepts the connection. */
    open() {
        this.readyState = 1
        this.onopen?.({})
    }

    /** The server sends a message. */
    receive(message: unknown) {
        this.onmessage?.({ data: JSON.stringify(message) })
    }

    /** The connection drops. */
    drop() {
        this.close()
    }
}

let sockets: FakeSocket[]
let statuses: LiveStatus[]
let messages: In[]

function connect(more: Partial<LiveOptions<In, Out>> = {}) {
    return connectLive<In, Out>({
        url: 'ws://live.test/feed',
        token: () => 'secret',
        onMessage: (message) => messages.push(message),
        onStatus: (status) => statuses.push(status),
        socket: (url) => {
            const socket = new FakeSocket(url)
            sockets.push(socket)
            return socket
        },
        jitter: 0,
        ...more,
    })
}

/** The latest socket, opened and signed in. */
function signIn(): FakeSocket {
    const socket = sockets.at(-1)
    if (socket === undefined) throw new Error('no socket')
    socket.open()
    socket.receive({ type: 'ready', account_id: 'a-1' })
    return socket
}

beforeEach(() => {
    jest.useFakeTimers()
    sockets = []
    statuses = []
    messages = []
})

afterEach(() => {
    jest.useRealTimers()
})

describe('connectLive', () => {
    test('sends the token first, and is open once the server is ready', () => {
        const live = connect()
        expect(live.status()).toBe('connecting')
        const socket = signIn()
        expect(socket.url).toBe('ws://live.test/feed')
        expect(socket.sent).toEqual([{ type: 'auth', token: 'secret' }])
        expect(live.status()).toBe('open')
        expect(statuses).toEqual(['open'])
        expect(messages).toEqual([{ type: 'ready', account_id: 'a-1' }])
    })

    test('hands on every message, and sends only once ready', () => {
        const live = connect()
        expect(live.send({ type: 'ping' })).toBe(false)
        const socket = signIn()
        socket.receive({ type: 'news', text: 'hello' })
        socket.onmessage?.({ data: 'not json' })
        expect(messages.at(-1)).toEqual({ type: 'news', text: 'hello' })
        expect(live.send({ type: 'ping' })).toBe(true)
        expect(socket.sent.at(-1)).toEqual({ type: 'ping' })
    })

    test('reconnects after a drop, the pause doubling up to the longest and starting over once ready', () => {
        connect({ minDelay: 100, maxDelay: 400 })
        signIn()
        // Each drop before the server is ready waits twice as long as the last, up to maxDelay.
        const pauses = [100, 200, 400, 400]
        for (const pause of pauses) {
            const before = sockets.length
            sockets.at(-1)?.drop()
            expect(statuses.at(-1)).toBe('connecting')
            jest.advanceTimersByTime(pause - 1)
            expect(sockets.length).toBe(before)
            jest.advanceTimersByTime(1)
            expect(sockets.length).toBe(before + 1)
        }
        // Ready again: the next drop waits the first pause.
        signIn()
        expect(statuses.at(-1)).toBe('open')
        const before = sockets.length
        sockets.at(-1)?.drop()
        jest.advanceTimersByTime(100)
        expect(sockets.length).toBe(before + 1)
        expect(sockets.at(-1)?.sent).toEqual([])
        sockets.at(-1)?.open()
        expect(sockets.at(-1)?.sent).toEqual([{ type: 'auth', token: 'secret' }])
    })

    test('an error closes the socket and reconnects', () => {
        connect({ minDelay: 100 })
        const socket = signIn()
        socket.onerror?.({})
        expect(socket.closed).toBe(true)
        jest.advanceTimersByTime(100)
        expect(sockets.length).toBe(2)
    })

    test('a refused token closes the feed for good', () => {
        const live = connect()
        const socket = sockets[0]
        socket?.open()
        socket?.receive({ type: 'error', code: 'unauthorized', message: 'Sign in first.' })
        expect(live.status()).toBe('closed')
        expect(socket?.closed).toBe(true)
        jest.advanceTimersByTime(60_000)
        expect(sockets.length).toBe(1)
        expect(messages).toEqual([{ type: 'error', code: 'unauthorized', message: 'Sign in first.' }])
    })

    test('no token closes the feed without opening a socket', () => {
        const live = connect({ token: () => null })
        expect(live.status()).toBe('closed')
        expect(sockets.length).toBe(0)
    })

    test('close stops reconnecting', () => {
        const live = connect({ minDelay: 100 })
        signIn()
        sockets[0]?.drop()
        live.close()
        jest.advanceTimersByTime(10_000)
        expect(sockets.length).toBe(1)
        expect(live.status()).toBe('closed')
    })

    test('sends a heartbeat while open, and stops it on a drop', () => {
        connect({ heartbeat: { every: 1_000, message: () => ({ type: 'ping' }) }, minDelay: 60_000 })
        const socket = signIn()
        jest.advanceTimersByTime(2_500)
        expect(socket.sent).toEqual([{ type: 'auth', token: 'secret' }, { type: 'ping' }, { type: 'ping' }])
        socket.drop()
        jest.advanceTimersByTime(5_000)
        expect(socket.sent.length).toBe(3)
    })

    test('reconnects when the feed is silent for too long', () => {
        connect({ silence: 5_000, minDelay: 100 })
        const socket = signIn()
        jest.advanceTimersByTime(4_000)
        socket.receive({ type: 'news', text: 'still here' })
        jest.advanceTimersByTime(4_000)
        expect(socket.closed).toBe(false)
        jest.advanceTimersByTime(1_000)
        expect(socket.closed).toBe(true)
        jest.advanceTimersByTime(100)
        expect(sockets.length).toBe(2)
    })

    test('gives up a silent socket at once, even when its close never completes', () => {
        connect({ silence: 5_000, minDelay: 100 })
        const socket = signIn()
        // A dead connection: closing it starts a handshake that never ends.
        socket.close = () => {
            socket.closed = true
        }
        jest.advanceTimersByTime(5_000)
        expect(socket.closed).toBe(true)
        expect(statuses.at(-1)).toBe('connecting')
        // A message still buffered on the old socket is dropped.
        socket.receive({ type: 'news', text: 'late' })
        expect(messages.at(-1)).toEqual({ type: 'ready', account_id: 'a-1' })
        jest.advanceTimersByTime(100)
        expect(sockets.length).toBe(2)
    })

    test('subscribes to topics now and again after a reconnect', () => {
        const live = connect({ topics: { subscribe: (topic) => ({ type: 'join', topic }), unsubscribe: (topic) => ({ type: 'leave', topic }) }, minDelay: 100 })
        const first = signIn()
        live.subscribe('orders')
        live.subscribe('orders')
        live.subscribe('drivers')
        live.unsubscribe('drivers')
        expect(first.sent).toEqual([
            { type: 'auth', token: 'secret' },
            { type: 'join', topic: 'orders' },
            { type: 'join', topic: 'drivers' },
            { type: 'leave', topic: 'drivers' },
        ])
        first.drop()
        jest.advanceTimersByTime(100)
        const second = signIn()
        expect(second.sent).toEqual([
            { type: 'auth', token: 'secret' },
            { type: 'join', topic: 'orders' },
        ])
    })

    test('subscribing without the topics option is an error', () => {
        const live = connect()
        expect(() => live.subscribe('orders')).toThrow()
    })
})

describe('backoff', () => {
    const delays = { minDelay: 500, maxDelay: 15_000, jitter: 0.25 }

    test('doubles up to the longest pause', () => {
        expect([0, 1, 2, 5, 20].map((attempt) => backoff(attempt, { ...delays, jitter: 0 }))).toEqual([500, 1_000, 2_000, 15_000, 15_000])
    })

    test('strays by up to the jitter either way', () => {
        expect(backoff(0, delays, () => 0)).toBe(375)
        expect(backoff(0, delays, () => 0.5)).toBe(500)
        expect(backoff(0, delays, () => 0.999_999)).toBeCloseTo(625, 2)
    })
})
