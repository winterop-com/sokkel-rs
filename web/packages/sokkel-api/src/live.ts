/**
 * A live feed over one WebSocket, as a sokkel server serves it: the client sends its token first
 * (`{"type":"auth","token":...}`), the server answers `{"type":"ready",...}` and then what is current
 * and every change, each a JSON object with a `type`. A refused token is answered
 * `{"type":"error","code":"unauthorized",...}`. A dropped connection opens again after a pause that
 * doubles each time; on each reconnect the server sends what is current again, so nothing is replayed.
 *
 * A server that writes sokkel-live's envelope (`{"topic":...,"seq":...,"kind":...,"payload":...}`) is
 * read with the `envelope` option: the same exchange, told apart by `kind`, with a gap in a topic's
 * `seq` taken as a lost connection.
 *
 * @module
 */

/** Any message on the feed: a JSON object whose `type` says which. */
export interface LiveMessage {
    type: string
}

/**
 * A message in the envelope that a sokkel-live server writes. It has the message's `kind` and
 * `payload`, the topic that it was published on, and its number there. The topic and the number are
 * both null for a message sent only to this client. Examples are what is current when the client
 * connects, and an answer to something that it sent.
 *
 * @example
 * ```ts
 * type ServerMessage =
 *     | (LiveEnvelope & { kind: 'ready'; payload: { account_id: string } })
 *     | (LiveEnvelope & { kind: 'said'; payload: { by: string; text: string } })
 * ```
 */
export interface LiveEnvelope {
    /** The topic that it was published on. Null when it was sent only to this client. */
    topic: string | null
    /** Its number on the topic, one more than the last. Null with no topic. */
    seq: number | null
    /** What kind of message it is. */
    kind: string
    /** The message itself, as its kind has it. Absent for a kind that has none. */
    payload?: unknown
}

/** What a client sends to a server that writes the envelope: a `kind` and its `payload`. */
export interface LiveEnvelopeOut {
    kind: string
    payload?: unknown
}

/** Any message a server sends: tagged by `type`, or in the envelope. */
export type LiveIn = LiveMessage | LiveEnvelope

/** Any message a client sends: tagged by `type`, or in the envelope's form. */
export type LiveOut = LiveMessage | LiveEnvelopeOut

/**
 * The state of the feed: it opens (or waits to open again), it is open and signed in, or it is
 * closed permanently.
 */
export type LiveStatus = 'connecting' | 'open' | 'closed'

/** The part of the browser's `WebSocket` that the feed uses, so that tests can give it a fake. */
export interface LiveSocket {
    readonly readyState: number
    onopen: ((event: unknown) => void) | null
    onmessage: ((event: { data: unknown }) => void) | null
    onclose: ((event: unknown) => void) | null
    onerror: ((event: unknown) => void) | null
    send(data: string): void
    close(): void
}

/** What makes a {@link LiveSocket}. The default is the browser's `WebSocket`. */
export type LiveSocketFactory = (url: string) => LiveSocket

/** The `readyState` of an open socket, as `WebSocket.OPEN`. */
const OPEN = 1

/** How {@link connectLive} reaches the feed and what it does with it. */
export interface LiveOptions<In extends LiveIn, Out extends LiveOut> {
    /** The feed's address, read at each connect: `ws://` or `wss://`. See {@link liveUrl}. */
    url: string | (() => string)
    /**
     * The session's token, read at each connect. If there is none, the feed closes. For a session
     * in a cookie, the socket's handshake sends the cookie by itself. Then give any value that
     * names the session signed in now (such as the account's id), with an `auth` that leaves it
     * out.
     */
    token: () => string | null | undefined
    /** Called with every message that the server sends, the ready and error messages included. */
    onMessage: (message: In) => void
    /** Called whenever the status changes. */
    onStatus?: (status: LiveStatus) => void
    /**
     * Says that the server writes sokkel-live's envelope ({@link LiveEnvelope}). Messages are then
     * identified by `kind`, and the defaults below read `kind` and `payload` instead of `type`. If
     * the `seq` of a message is not one more than the last on its topic, some messages were lost on
     * the way. The feed is then dropped and opened again, so that the server sends what is current.
     * The app does not continue after the gap. Off by default.
     */
    envelope?: boolean
    /**
     * The first message, which has the token. The default is `{ type: 'auth', token }`, and
     * `{ kind: 'auth', payload: { token } }` with `envelope`.
     */
    auth?: (token: string) => Out
    /**
     * Whether a message says that the feed is open for the token. The default is a message of the
     * kind or type `ready`.
     */
    isReady?: (message: In) => boolean
    /**
     * Whether a message says that the token is refused. A retry cannot correct that, so the feed
     * closes permanently. The default is an `error` whose `code` is `unauthorized` (in its
     * `payload` with `envelope`).
     */
    isRefused?: (message: In) => boolean
    /**
     * The messages that subscribe to a topic and leave it, for a server with topics. The feed
     * subscribes again after every reconnect to the topics asked for with
     * {@link LiveConnection.subscribe}.
     */
    topics?: { subscribe: (topic: string) => Out; unsubscribe: (topic: string) => Out }
    /**
     * Sends `message()` every `every` milliseconds while open, so that proxies do not close an idle
     * feed.
     */
    heartbeat?: { every: number; message: () => Out }
    /**
     * Reconnects when nothing was received for this many milliseconds while open. Use it only for a
     * server that sends something at least that often. Off by default.
     */
    silence?: number
    /**
     * The first pause before a reconnect, in milliseconds. The default is 500. It doubles up to
     * `maxDelay`.
     */
    minDelay?: number
    /** The longest pause before a reconnect, in milliseconds. The default is 15 000. */
    maxDelay?: number
    /**
     * How much a pause can differ from its length, as a share of it. Thus many clients do not
     * return at the same time. The default is 0.25.
     */
    jitter?: number
    /**
     * The longest random time, in milliseconds, that is added to the first pause after some closes.
     * These are the closes that a server can send to every client at the same time:
     *
     * - going away (1001), from a server that stops
     * - behind (1013), which a server sends to all of its clients when it lost messages itself
     *
     * Thus the clients do not all return together. The default is 5 000. Use 0 for none.
     */
    spread?: number
    /** Opens a socket. The default is `new WebSocket(url)`. */
    socket?: LiveSocketFactory
}

/** An open live feed, until {@link LiveConnection.close}. */
export interface LiveConnection<Out extends LiveOut> {
    /** Sends a message if the feed is open and signed in. Returns false when it was not sent. */
    send(message: Out): boolean
    /**
     * Subscribes to a topic now, if open, and after every reconnect. It needs the `topics` option.
     */
    subscribe(topic: string): void
    /** Leaves a topic. */
    unsubscribe(topic: string): void
    /** Closes the feed, and does not reconnect. */
    close(): void
    /** The state of the feed. */
    status(): LiveStatus
}

/**
 * The address of a feed at `path` on the page's own host. It is `wss://` on a page served over
 * HTTPS, and `ws://` on others.
 *
 * @example
 * ```ts
 * liveUrl('/api/live') // 'wss://example.com/api/live' on https://example.com
 * ```
 */
export function liveUrl(path: string): string {
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws'
    return `${scheme}://${location.host}${path}`
}

/** Whether a close event carries a code a server may send all of its clients at once: 1001 or 1013. */
function closedTogether(event: unknown): boolean {
    const code = typeof event === 'object' && event !== null && 'code' in event ? event.code : undefined
    return code === 1001 || code === 1013
}

/**
 * The pause before reconnect number `attempt` (from 0), in milliseconds. It is `minDelay`, doubled
 * each time up to `maxDelay`, and then made longer or shorter by up to `jitter` of itself. `random`
 * gives a number in [0, 1).
 *
 * @example
 * ```ts
 * backoff(0, { minDelay: 500, maxDelay: 15_000, jitter: 0 }) // 500
 * backoff(3, { minDelay: 500, maxDelay: 15_000, jitter: 0 }) // 4000
 * backoff(9, { minDelay: 500, maxDelay: 15_000, jitter: 0 }) // 15000
 * ```
 */
export function backoff(attempt: number, delays: { minDelay: number; maxDelay: number; jitter: number }, random: () => number = Math.random): number {
    const pause = Math.min(delays.maxDelay, delays.minDelay * 2 ** attempt)
    return pause * (1 - delays.jitter + random() * 2 * delays.jitter)
}

/** The kind of a message, by its `kind` in the envelope and its `type` otherwise. */
function kindOf(message: LiveIn, envelope: boolean): unknown {
    return envelope ? (message as LiveEnvelope).kind : (message as LiveMessage).type
}

function refusedByDefault(message: LiveIn, envelope: boolean): boolean {
    const fields = envelope ? (message as LiveEnvelope).payload : message
    return kindOf(message, envelope) === 'error' && typeof fields === 'object' && fields !== null && (fields as { code?: unknown }).code === 'unauthorized'
}

/**
 * Opens the live feed and keeps it open until `close`. `In` is the union of messages that the
 * server sends, and `Out` of those that the client sends. Both are tagged by `type`, or are in the
 * envelope with `envelope`.
 *
 * @example
 * ```ts
 * const live = connectLive<ServerMessage, ClientMessage>({
 *     url: liveUrl('/api/live'),
 *     token: () => sessions.get()?.token,
 *     onMessage: (message) => {
 *         if (message.type === 'order') keepOrder(message.order)
 *     },
 * })
 * live.send({ type: 'position', position })
 * ```
 */
export function connectLive<In extends LiveIn, Out extends LiveOut>(options: LiveOptions<In, Out>): LiveConnection<Out> {
    const delays = { minDelay: options.minDelay ?? 500, maxDelay: options.maxDelay ?? 15_000, jitter: options.jitter ?? 0.25 }
    const spread = options.spread ?? 5_000
    const makeSocket: LiveSocketFactory = options.socket ?? ((url) => new WebSocket(url) as unknown as LiveSocket)
    const envelope = options.envelope ?? false
    const isReady = options.isReady ?? ((message: In) => kindOf(message, envelope) === 'ready')
    const isRefused = options.isRefused ?? ((message: In) => refusedByDefault(message, envelope))
    const auth =
        options.auth ??
        ((token: string) => (envelope ? { kind: 'auth', payload: { token } } : { type: 'auth', token }) as unknown as Out)
    const topics = new Set<string>()
    /** With `envelope`: the last `seq` seen on each topic since this socket opened, or since the topic was subscribed to. */
    const seqs = new Map<string, number>()
    let socket: LiveSocket | null = null
    let status: LiveStatus = 'connecting'
    let ready = false
    let stopped = false
    let attempt = 0
    /** Whether the last socket was closed with a code the server may send every client at once. */
    let together = false
    let retryTimer: ReturnType<typeof setTimeout> | undefined
    let heartbeatTimer: ReturnType<typeof setInterval> | undefined
    let silenceTimer: ReturnType<typeof setTimeout> | undefined

    const setStatus = (next: LiveStatus) => {
        if (next === status) return
        status = next
        options.onStatus?.(next)
    }

    const sendNow = (message: Out): boolean => {
        if (socket === null || !ready || socket.readyState !== OPEN) return false
        socket.send(JSON.stringify(message))
        return true
    }

    const quiet = () => {
        clearInterval(heartbeatTimer)
        clearTimeout(silenceTimer)
        heartbeatTimer = undefined
        silenceTimer = undefined
    }

    /** The socket `ws` is gone: forget it and open another after a pause. */
    const lost = (ws: LiveSocket) => {
        if (socket !== ws) return
        socket = null
        ready = false
        quiet()
        retry()
    }

    const listen = (ws: LiveSocket) => {
        if (options.silence === undefined) return
        clearTimeout(silenceTimer)
        // Heard nothing for too long: the connection is likely dead without having closed. Its closing
        // handshake may never finish, so it is given up now rather than when it reports closed.
        silenceTimer = setTimeout(() => {
            lost(ws)
            ws.close()
        }, options.silence)
    }

    /** Whether `message` is not the next on its topic, and notes it as the last there. */
    const skipped = ({ topic, seq }: LiveEnvelope): boolean => {
        if (typeof topic !== 'string' || typeof seq !== 'number') return false
        const last = seqs.get(topic)
        seqs.set(topic, seq)
        return last !== undefined && seq !== last + 1
    }

    const retry = () => {
        if (stopped) return
        setStatus('connecting')
        const pause = backoff(attempt, delays) + (together && attempt === 0 ? Math.random() * spread : 0)
        together = false
        attempt += 1
        retryTimer = setTimeout(open, pause)
    }

    const open = () => {
        if (stopped) return
        const token = options.token()
        if (token === null || token === undefined) {
            stop()
            return
        }
        ready = false
        seqs.clear()
        const ws = makeSocket(typeof options.url === 'function' ? options.url() : options.url)
        socket = ws
        ws.onopen = () => {
            if (socket !== ws) return
            ws.send(JSON.stringify(auth(token)))
            listen(ws)
        }
        ws.onmessage = (event) => {
            if (socket !== ws) return
            let message: In
            try {
                message = JSON.parse(String(event.data)) as In
            } catch {
                return
            }
            if (typeof message !== 'object' || message === null) return
            listen(ws)
            if (envelope && skipped(message as LiveEnvelope)) {
                // Messages were lost on the way: what the app holds may be wrong. Start again, and the
                // server sends what is current.
                lost(ws)
                ws.close()
                return
            }
            if (isReady(message)) {
                ready = true
                attempt = 0
                setStatus('open')
                if (options.topics !== undefined) for (const topic of topics) ws.send(JSON.stringify(options.topics.subscribe(topic)))
                if (options.heartbeat !== undefined) {
                    const { every, message: beat } = options.heartbeat
                    clearInterval(heartbeatTimer)
                    heartbeatTimer = setInterval(() => sendNow(beat()), every)
                }
            }
            options.onMessage(message)
            // A token the server refuses will not get better by trying again.
            if (isRefused(message)) stop()
        }
        ws.onclose = (event) => {
            if (socket === ws) together = closedTogether(event)
            lost(ws)
        }
        ws.onerror = () => ws.close()
    }

    const stop = () => {
        stopped = true
        clearTimeout(retryTimer)
        quiet()
        const ws = socket
        socket = null
        ready = false
        ws?.close()
        setStatus('closed')
    }

    open()
    return {
        send: sendNow,
        subscribe(topic) {
            if (options.topics === undefined) throw new Error('subscribe needs the topics option')
            if (topics.has(topic)) return
            topics.add(topic)
            // A new subscription has its own count: the server can start a topic at 1 again.
            seqs.delete(topic)
            sendNow(options.topics.subscribe(topic))
        },
        unsubscribe(topic) {
            if (options.topics === undefined || !topics.delete(topic)) return
            seqs.delete(topic)
            sendNow(options.topics.unsubscribe(topic))
        },
        close: stop,
        status: () => status,
    }
}
