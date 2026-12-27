/**
 * The text on the wire, from the data that the tests of the Rust crate `sokkel-live` read too
 * (`crates/sokkel-live/tests/wire.rs`). Thus the server and this client cannot move apart unseen.
 */
import { afterEach, beforeEach, describe, expect, jest, spyOn, test } from 'bun:test'

import wire from '../../../../crates/sokkel-live/tests/data/wire.json'
import { connectLive, type LiveEnvelope, type LiveEnvelopeOut, type LiveSocket } from './live'

/** A socket that keeps the exact text sent. */
class TextSocket implements LiveSocket {
    readyState = 1
    sent: string[] = []
    closed = false
    onopen: ((event: unknown) => void) | null = null
    onmessage: ((event: { data: unknown }) => void) | null = null
    onclose: ((event: unknown) => void) | null = null
    onerror: ((event: unknown) => void) | null = null

    send(data: string) {
        this.sent.push(data)
    }

    close(code?: number, reason?: string) {
        if (this.closed) return
        this.closed = true
        this.readyState = 3
        this.onclose?.({ code, reason })
    }
}

let sockets: TextSocket[]
let got: LiveEnvelope[]

function connect() {
    return connectLive<LiveEnvelope, LiveEnvelopeOut>({
        url: 'ws://live.test/feed',
        token: () => 'secret',
        envelope: true,
        onMessage: (message) => got.push(message),
        topics: {
            subscribe: (topic) => ({ kind: 'join', payload: { topic } }),
            unsubscribe: (topic) => ({ kind: 'leave', payload: { topic } }),
        },
        socket: () => {
            const socket = new TextSocket()
            sockets.push(socket)
            return socket
        },
        jitter: 0,
        minDelay: 100,
        spread: 4_000,
    })
}

/** The latest socket, open and signed in with the shared `ready`. */
function signIn(): TextSocket {
    const socket = sockets.at(-1)
    if (socket === undefined) throw new Error('no socket')
    socket.onopen?.({})
    socket.onmessage?.({ data: wire.server[0]?.text })
    return socket
}

beforeEach(() => {
    jest.useFakeTimers()
    sockets = []
    got = []
})

afterEach(() => {
    jest.useRealTimers()
})

describe('the live feed on the wire', () => {
    test('the client writes each message as the server reads it', () => {
        const live = connect()
        const socket = signIn()
        live.subscribe('room:lobby')
        live.unsubscribe('room:lobby')
        live.send({ kind: 'ping' })
        expect(socket.sent).toEqual(wire.client.map((message) => message.text))
    })

    test('the client reads each message as the server writes it', () => {
        const live = connect()
        const socket = signIn()
        expect(live.status()).toBe('open')
        for (const frame of wire.server.slice(1)) socket.onmessage?.({ data: frame.text })
        expect(got.map(({ topic, seq }) => ({ topic, seq }))).toEqual(wire.server.map(({ topic, seq }) => ({ topic, seq })))
        expect(got.map((message) => message.kind)).toEqual(['ready', 'said', 'emptied', 'said', 'said'])
        expect(got[1]?.payload).toEqual({ by: 'ada', text: 'Hei på deg' })
        expect(got[2]?.payload).toBeUndefined()
        expect(got[3]?.payload).toEqual({ by: 'grace', text: '"quoted"\nand a new line' })
        expect(socket.closed).toBe(false)
    })

    test('a lost message starts the feed again', () => {
        connect()
        const socket = signIn()
        for (const frame of wire.server.slice(1)) socket.onmessage?.({ data: frame.text })
        socket.onmessage?.({ data: wire.gap.text })
        expect(socket.closed).toBe(true)
        expect(got).toHaveLength(wire.server.length)
        jest.advanceTimersByTime(4_100)
        expect(sockets).toHaveLength(2)
    })

    test('a refused token closes the feed permanently', () => {
        const live = connect()
        sockets[0]?.onopen?.({})
        sockets[0]?.onmessage?.({ data: wire.refused.text })
        expect(live.status()).toBe('closed')
        jest.advanceTimersByTime(60_000)
        expect(sockets).toHaveLength(1)
    })

    for (const { name, code, reason, together } of wire.closes) {
        test(`after the close "${name}", the clients ${together ? 'spread their return' : 'return after the first pause'}`, () => {
            const random = spyOn(Math, 'random').mockReturnValue(0.5)
            try {
                const live = connect()
                signIn().close(code, reason)
                jest.advanceTimersByTime(together ? 2_099 : 99)
                expect(sockets).toHaveLength(1)
                jest.advanceTimersByTime(1)
                expect(sockets).toHaveLength(2)
                live.close()
            } finally {
                random.mockRestore()
            }
        })
    }
})
