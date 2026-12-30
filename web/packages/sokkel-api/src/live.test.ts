import { afterEach, beforeEach, describe, expect, jest, spyOn, test } from 'bun:test'

import { backoff, connectLive, type LiveEnvelope, type LiveOptions, type LiveSocket, type LiveStatus } from './live'
import { openFeed, type Rendered } from './live-feed'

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

    /** The server closes the connection with `code`. */
    closedBy(code: number) {
        this.closed = true
        this.readyState = 3
        this.onclose?.({ code })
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

    test('a close before the server is ready, with no refusal, is tried again', () => {
        // A server that cannot look the session up closes with 1013 (try again later).
        const live = connect({ minDelay: 100, spread: 0 })
        sockets.at(-1)?.open()
        sockets.at(-1)?.closedBy(1013)
        expect(live.status()).toBe('connecting')
        jest.advanceTimersByTime(100)
        expect(sockets).toHaveLength(2)
        signIn()
        expect(live.status()).toBe('open')
    })

    test('after a close every client may get at once, the first pause is spread', () => {
        const random = spyOn(Math, 'random').mockReturnValue(0.5)
        try {
            const live = connect({ spread: 4_000 })
            signIn().closedBy(1013)
            jest.advanceTimersByTime(2_499)
            expect(sockets).toHaveLength(1)
            jest.advanceTimersByTime(1)
            expect(sockets).toHaveLength(2)
            // Ready again, then a server stopping: spread again.
            signIn().closedBy(1001)
            jest.advanceTimersByTime(2_499)
            expect(sockets).toHaveLength(2)
            jest.advanceTimersByTime(1)
            expect(sockets).toHaveLength(3)
            // A drop with another code is not, and neither is the next pause after a spread one.
            signIn().closedBy(1006)
            jest.advanceTimersByTime(500)
            expect(sockets).toHaveLength(4)
            signIn().closedBy(1013)
            jest.advanceTimersByTime(2_499)
            expect(sockets).toHaveLength(4)
            jest.advanceTimersByTime(1)
            expect(sockets).toHaveLength(5)
            sockets.at(-1)?.drop()
            jest.advanceTimersByTime(999)
            expect(sockets).toHaveLength(5)
            jest.advanceTimersByTime(1)
            expect(sockets).toHaveLength(6)
            live.close()
        } finally {
            random.mockRestore()
        }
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

describe('connectLive with the envelope', () => {
    type EnvIn = LiveEnvelope &
        (
            | { kind: 'ready'; payload: { account_id: string } }
            | { kind: 'error'; payload: { code: string; message: string } }
            | { kind: 'news'; payload: { text: string } }
        )
    type EnvOut = { kind: 'auth'; payload: { token: string } } | { kind: 'ping' } | { kind: 'join' | 'leave'; payload: { topic: string } }

    let got: EnvIn[]

    function connectEnvelope(more: Partial<LiveOptions<EnvIn, EnvOut>> = {}) {
        got = []
        return connectLive<EnvIn, EnvOut>({
            url: 'ws://live.test/feed',
            token: () => 'secret',
            envelope: true,
            onMessage: (message) => got.push(message),
            onStatus: (status) => statuses.push(status),
            socket: (url) => {
                const socket = new FakeSocket(url)
                sockets.push(socket)
                return socket
            },
            jitter: 0,
            minDelay: 100,
            ...more,
        })
    }

    const ready: EnvIn = { topic: null, seq: null, kind: 'ready', payload: { account_id: 'a-1' } }
    const news = (seq: number, text = `news ${seq}`): EnvIn => ({ topic: 'a-1', seq, kind: 'news', payload: { text } })

    function signInEnvelope(): FakeSocket {
        const socket = sockets.at(-1)
        if (socket === undefined) throw new Error('no socket')
        socket.open()
        socket.receive(ready)
        return socket
    }

    test('sends the token in the envelope, and is open on the ready kind', () => {
        const live = connectEnvelope()
        const socket = signInEnvelope()
        expect(socket.sent).toEqual([{ kind: 'auth', payload: { token: 'secret' } }])
        expect(live.status()).toBe('open')
        expect(got).toEqual([ready])
    })

    test('a refused token, its code in the payload, closes the feed for good', () => {
        const live = connectEnvelope()
        sockets[0]?.open()
        sockets[0]?.receive({ topic: null, seq: null, kind: 'error', payload: { code: 'unauthorized', message: 'Sign in first.' } })
        expect(live.status()).toBe('closed')
        jest.advanceTimersByTime(60_000)
        expect(sockets.length).toBe(1)
    })

    test('hands on each message in turn on a topic, and those sent to this client alone', () => {
        connectEnvelope()
        const socket = signInEnvelope()
        socket.receive(news(7))
        socket.receive(news(8))
        socket.receive({ topic: null, seq: null, kind: 'news', payload: { text: 'just you' } })
        socket.receive(news(9))
        expect(got.map((m) => (m.kind === 'news' ? m.payload.text : m.kind))).toEqual(['ready', 'news 7', 'news 8', 'just you', 'news 9'])
        expect(socket.closed).toBe(false)
    })

    test('a gap in a topic\'s seq drops the message and starts again, the count fresh on the new socket', () => {
        connectEnvelope()
        const first = signInEnvelope()
        first.receive(news(3))
        first.receive(news(5))
        expect(first.closed).toBe(true)
        expect(got.map((m) => m.kind)).toEqual(['ready', 'news'])
        expect(statuses.at(-1)).toBe('connecting')
        jest.advanceTimersByTime(100)
        const second = signInEnvelope()
        // The new socket's first seq is not held against the last one's.
        second.receive(news(40))
        second.receive(news(41))
        expect(second.closed).toBe(false)
        expect(got.at(-1)).toEqual(news(41))
    })

    test('topics are counted apart', () => {
        connectEnvelope()
        const socket = signInEnvelope()
        socket.receive(news(1))
        socket.receive({ topic: 'b-2', seq: 90, kind: 'news', payload: { text: 'other' } })
        socket.receive(news(2))
        expect(socket.closed).toBe(false)
    })

    test('a topic that is left and joined again has a new count', () => {
        const live = connectEnvelope({
            topics: { subscribe: (topic) => ({ kind: 'join', payload: { topic } }), unsubscribe: (topic) => ({ kind: 'leave', payload: { topic } }) },
        })
        const socket = signInEnvelope()
        const room = (seq: number): EnvIn => ({ topic: 'room', seq, kind: 'news', payload: { text: `room ${seq}` } })
        live.subscribe('room')
        socket.receive(room(1))
        socket.receive(room(2))
        socket.receive(room(3))
        live.unsubscribe('room')
        live.subscribe('room')
        // The server counts a topic from 1 again when its last subscriber left it.
        socket.receive(room(1))
        socket.receive(room(2))
        expect(socket.closed).toBe(false)
        expect(sockets.length).toBe(1)
        expect(got.at(-1)).toEqual(room(2))
        // A gap in the new count is still a gap.
        socket.receive(room(4))
        expect(socket.closed).toBe(true)
        expect(got.at(-1)).toEqual(room(2))
    })

    test('without the envelope option, topic and seq are left alone', () => {
        connect()
        const socket = signIn()
        socket.receive({ type: 'news', text: 'a', topic: 't', seq: 1 })
        socket.receive({ type: 'news', text: 'b', topic: 't', seq: 9 })
        expect(socket.closed).toBe(false)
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

describe('openFeed', () => {
    const options = {
        url: 'ws://live.test/feed',
        socket: (url: string) => {
            const socket = new FakeSocket(url)
            sockets.push(socket)
            return socket
        },
        jitter: 0,
    }

    test('drops what the old feed sends once a render gives another token', () => {
        const first: In[] = []
        const second: In[] = []
        const rendered: { current: Rendered<In> } = { current: { token: 'first', onMessage: (message) => first.push(message) } }
        const live = openFeed<In, Out>('first', rendered, (status) => statuses.push(status), options)
        const socket = signIn()
        socket.receive({ type: 'news', text: 'for the first' })
        expect(first.at(-1)).toEqual({ type: 'news', text: 'for the first' })
        expect(statuses).toEqual(['open'])

        // The render for the next account has run; React has not yet run the old feed's cleanup.
        rendered.current = { token: 'second', onMessage: (message) => second.push(message) }
        socket.receive({ type: 'news', text: 'late, for the first' })
        socket.drop()
        expect(second).toEqual([])
        expect(first.at(-1)).toEqual({ type: 'news', text: 'for the first' })
        expect(statuses).toEqual(['open'])
        live.close()
    })

    test('hands every message to the latest handler while the token stays', () => {
        const heard: string[] = []
        const rendered: { current: Rendered<In> } = { current: { token: 'same', onMessage: () => heard.push('old') } }
        openFeed<In, Out>('same', rendered, (status) => statuses.push(status), options)
        const socket = signIn()
        rendered.current = { token: 'same', onMessage: () => heard.push('new') }
        socket.receive({ type: 'news', text: 'hello' })
        expect(heard).toEqual(['old', 'new'])
    })
})
