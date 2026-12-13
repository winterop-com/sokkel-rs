/**
 * React hooks over the session store and the live feed: `@winterop-com/sokkel-api/react`.
 * The main entry has no React in it.
 *
 * @module
 */
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'

import { connectLive, type LiveConnection, type LiveMessage, type LiveOptions, type LiveStatus } from './live'
import type { Session, SessionStore } from './session'

/**
 * The store's session, re-rendering when it changes.
 *
 * @example
 * ```tsx
 * const session = useStoredSession(sessions)
 * return session === null ? <SignIn /> : <Home me={session.me} />
 * ```
 */
export function useStoredSession<Me>(store: SessionStore<Me>): Session<Me> | null {
    return useSyncExternalStore(store.subscribe, store.get, () => null)
}

/** The live feed as a hook gives it: where it stands, and a `send` that stays the same between renders. */
export interface LiveHook<Out extends LiveMessage> {
    status: LiveStatus
    send: (message: Out) => boolean
}

/**
 * The live feed for as long as the calling component is mounted and `token` is set. Every message
 * goes to the latest `onMessage` given; a new token opens a new feed. `options` is read when the feed
 * opens.
 *
 * @example
 * ```tsx
 * const { status, send } = useLive<ServerMessage, ClientMessage>(session?.token ?? null, (message) => {
 *     if (message.type === 'order') keepOrder(message.order)
 * }, { url: () => liveUrl('/api/live') })
 * ```
 */
export function useLive<In extends LiveMessage, Out extends LiveMessage>(
    token: string | null,
    onMessage: (message: In) => void,
    options: Omit<LiveOptions<In, Out>, 'token' | 'onMessage' | 'onStatus'>,
): LiveHook<Out> {
    const handler = useRef(onMessage)
    handler.current = onMessage
    const settings = useRef(options)
    settings.current = options
    const connection = useRef<LiveConnection<Out> | null>(null)
    const [status, setStatus] = useState<LiveStatus>(token === null ? 'closed' : 'connecting')
    useEffect(() => {
        if (token === null) {
            setStatus('closed')
            return
        }
        setStatus('connecting')
        const live = connectLive<In, Out>({
            ...settings.current,
            token: () => token,
            onMessage: (message) => handler.current(message),
            onStatus: setStatus,
        })
        connection.current = live
        return () => {
            connection.current = null
            live.close()
        }
    }, [token])
    const send = useRef((message: Out) => connection.current?.send(message) ?? false)
    return { status, send: send.current }
}
