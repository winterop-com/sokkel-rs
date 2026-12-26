/**
 * React hooks over the session store, the live feed and files behind the session's token:
 * `@winterop-com/sokkel-api/react`. The main entry has no React in it.
 *
 * @module
 */
import type { Client } from 'openapi-fetch'
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'

import { type FileUrl, fileFor, type FileUrlOptions, type Loaded, loadFileUrl } from './file-url'
import type { LiveConnection, LiveIn, LiveOptions, LiveOut, LiveStatus } from './live'
import { openFeed, type Rendered } from './live-feed'
import type { Session, SessionStore } from './session'

export type { FileUrl, FileUrlOptions } from './file-url'

/**
 * The store's session. The component renders again when it changes.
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

/**
 * The live feed as a hook gives it: its state, and a `send` that stays the same between renders.
 */
export interface LiveHook<Out extends LiveOut> {
    status: LiveStatus
    send: (message: Out) => boolean
}

/**
 * The live feed, for as long as the component that calls it is mounted and `token` is set. Every
 * message goes to the latest `onMessage` given. `options` is read when the feed opens.
 *
 * A new token opens a new feed. From the render that gives the new token, nothing that the old feed
 * sends gets to a handler or the status.
 *
 * @example
 * ```tsx
 * const { status, send } = useLive<ServerMessage, ClientMessage>(session?.token ?? null, (message) => {
 *     if (message.type === 'order') keepOrder(message.order)
 * }, { url: () => liveUrl('/api/live') })
 * ```
 */
export function useLive<In extends LiveIn, Out extends LiveOut>(
    token: string | null,
    onMessage: (message: In) => void,
    options: Omit<LiveOptions<In, Out>, 'token' | 'onMessage' | 'onStatus'>,
): LiveHook<Out> {
    const rendered = useRef<Rendered<In>>({ token, onMessage })
    rendered.current = { token, onMessage }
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
        const live = openFeed<In, Out>(token, rendered, setStatus, settings.current)
        connection.current = live
        return () => {
            connection.current = null
            live.close()
        }
    }, [token])
    const send = useRef((message: Out) => connection.current?.send(message) ?? false)
    return { status, send: send.current }
}

/**
 * A file behind the session's token, as an object URL that an `<img src>` (or a link, or a
 * `<video>`) can use. An `<img src>` cannot send a token. Thus the file is fetched through `api`,
 * which can.
 *
 * `path` is the file's path as the server gives it, such as `/api/files/f-1`. Null fetches nothing.
 * `options` is read when the fetch starts. When the component unmounts or `path` changes, the URL
 * is revoked, and a fetch still in progress is aborted. A refusal is a `ProblemError` in `error`. A
 * 401 also calls the client's `onUnauthorized`.
 *
 * @example
 * ```tsx
 * const photo = useFileUrl(api, account.photo_path)
 * if (photo.error !== null) return <p>{photo.error.message}</p>
 * return photo.url === null ? <Spinner /> : <img src={photo.url} alt="" />
 * ```
 */
export function useFileUrl<Paths extends object>(api: Client<Paths>, path: string | null, options: FileUrlOptions = {}): FileUrl {
    const settings = useRef(options)
    settings.current = options
    const [loaded, setLoaded] = useState<Loaded | null>(null)
    useEffect(() => {
        if (path === null) return
        const stop = loadFileUrl(api, path, (file) => setLoaded({ api, path, file }), settings.current)
        return () => {
            stop()
            // Its URL is revoked now: going back to this path must fetch again, not show it.
            setLoaded(null)
        }
    }, [api, path])
    return fileFor(loaded, api, path)
}
