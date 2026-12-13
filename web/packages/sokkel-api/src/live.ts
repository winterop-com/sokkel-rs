/**
 * A live feed over one WebSocket, as a sokkel server serves it: the client sends its token first
 * (`{"type":"auth","token":...}`), the server answers `{"type":"ready",...}` and then what is current
 * and every change, each a JSON object with a `type`. A refused token is answered
 * `{"type":"error","code":"unauthorized",...}`. A dropped connection opens again after a pause that
 * doubles each time; on each reconnect the server sends what is current again, so nothing is replayed.
 *
 * @module
 */

/** Any message on the feed: a JSON object whose `type` says which. */
export interface LiveMessage {
    type: string
}

/** Where the feed stands: opening (or waiting to reopen), open and signed in, or closed for good. */
export type LiveStatus = 'connecting' | 'open' | 'closed'

/** The part of the browser's `WebSocket` the feed uses, so tests can hand it a fake. */
export interface LiveSocket {
    readonly readyState: number
    onopen: ((event: unknown) => void) | null
    onmessage: ((event: { data: unknown }) => void) | null
    onclose: ((event: unknown) => void) | null
    onerror: ((event: unknown) => void) | null
    send(data: string): void
    close(): void
}

/** What makes a {@link LiveSocket}: the browser's `WebSocket` by default. */
export type LiveSocketFactory = (url: string) => LiveSocket

/** The `readyState` of an open socket, as `WebSocket.OPEN`. */
const OPEN = 1

/** How {@link connectLive} reaches the feed and what it does with it. */
export interface LiveOptions<In extends LiveMessage, Out extends LiveMessage> {
    /** The feed's address, read at each connect: `ws://` or `wss://`. See {@link liveUrl}. */
    url: string | (() => string)
    /** The session's token, read at each connect; none closes the feed. */
    token: () => string | null | undefined
    /** Called with every message the server sends, the ready and error messages included. */
    onMessage: (message: In) => void
    /** Called whenever the status changes. */
    onStatus?: (status: LiveStatus) => void
    /** The first message, carrying the token; `{ type: 'auth', token }` by default. */
    auth?: (token: string) => Out
    /** Whether a message says the feed is open for the token; `type === 'ready'` by default. */
    isReady?: (message: In) => boolean
    /**
     * Whether a message says the token is refused, which no retry mends: the feed closes for good.
     * By default an `error` whose `code` is `unauthorized`.
     */
    isRefused?: (message: In) => boolean
    /**
     * For a server with topics: the messages that subscribe to a topic and leave it. Topics asked for
     * with {@link LiveConnection.subscribe} are subscribed again after every reconnect.
     */
    topics?: { subscribe: (topic: string) => Out; unsubscribe: (topic: string) => Out }
    /** Sends `message()` every `every` milliseconds while open, so proxies do not close an idle feed. */
    heartbeat?: { every: number; message: () => Out }
    /**
     * Reconnects when nothing has come for this many milliseconds while open. Only for a server that
     * sends something at least that often; off by default.
     */
    silence?: number
    /** The first pause before reconnecting, in milliseconds; 500 by default. It doubles up to `maxDelay`. */
    minDelay?: number
    /** The longest pause before reconnecting, in milliseconds; 15 000 by default. */
    maxDelay?: number
    /** How far a pause may stray from its length, as a share of it, so many clients do not return at once; 0.25 by default. */
    jitter?: number
    /** Opens a socket; `new WebSocket(url)` by default. */
    socket?: LiveSocketFactory
}

/** An open live feed, until {@link LiveConnection.close}. */
export interface LiveConnection<Out extends LiveMessage> {
    /** Sends a message if the feed is open and signed in; false when it was not sent. */
    send(message: Out): boolean
    /** Subscribes to a topic now, if open, and after every reconnect. Needs the `topics` option. */
    subscribe(topic: string): void
    /** Leaves a topic. */
    unsubscribe(topic: string): void
    /** Closes the feed and stops reconnecting. */
    close(): void
    /** Where the feed stands. */
    status(): LiveStatus
}

/**
 * The address of a feed at `path` on the page's own host: `wss://` on a page served over HTTPS,
 * `ws://` otherwise.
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

/**
 * The pause before reconnect number `attempt` (from 0), in milliseconds: `minDelay` doubled each
 * time up to `maxDelay`, moved by up to `jitter` of itself either way. `random` gives a number in [0, 1).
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

function refusedByDefault(message: LiveMessage): boolean {
    return message.type === 'error' && (message as { code?: unknown }).code === 'unauthorized'
}

/**
 * Opens the live feed and keeps it open until `close`. `In` is the union of messages the server
 * sends, `Out` of those the client sends, both tagged by `type`.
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
export function connectLive<In extends LiveMessage, Out extends LiveMessage>(options: LiveOptions<In, Out>): LiveConnection<Out> {
    const delays = { minDelay: options.minDelay ?? 500, maxDelay: options.maxDelay ?? 15_000, jitter: options.jitter ?? 0.25 }
    const makeSocket: LiveSocketFactory = options.socket ?? ((url) => new WebSocket(url) as unknown as LiveSocket)
    const isReady = options.isReady ?? ((message: In) => message.type === 'ready')
    const isRefused = options.isRefused ?? refusedByDefault
    const auth = options.auth ?? ((token: string) => ({ type: 'auth', token }) as unknown as Out)
    const topics = new Set<string>()
    let socket: LiveSocket | null = null
    let status: LiveStatus = 'connecting'
    let ready = false
    let stopped = false
    let attempt = 0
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

    const retry = () => {
        if (stopped) return
        setStatus('connecting')
        const pause = backoff(attempt, delays)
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
        ws.onclose = () => lost(ws)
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
            sendNow(options.topics.subscribe(topic))
        },
        unsubscribe(topic) {
            if (options.topics === undefined || !topics.delete(topic)) return
            sendNow(options.topics.unsubscribe(topic))
        },
        close: stop,
        status: () => status,
    }
}
