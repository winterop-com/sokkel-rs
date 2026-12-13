/**
 * The live feed: one WebSocket to `/api/live` while the app is signed in. The client is
 * `@winterop-com/sokkel-api`'s: it sends the session's token first, hands every message the server
 * sends to the app, and reconnects with a growing pause when the connection drops. The server says
 * `ready` on each connect, and the app fetches what is current then, so nothing is replayed.
 */
import { liveUrl, type LiveStatus } from '@winterop-com/sokkel-api'
import { useLive as useFeed } from '@winterop-com/sokkel-api/react'

import type { components } from './schema'

export type ServerMessage = components['schemas']['ServerMessage']
export type ClientMessage = components['schemas']['ClientMessage']
export type { LiveStatus }

/** Where the feed is, on the page's own host. */
const feedUrl = () => liveUrl('/api/live')

/**
 * The live feed for as long as the calling component is mounted and `token` is set: every message
 * goes to `onMessage` (the latest one given). `status` says whether it is open.
 */
export function useLive(token: string | null, onMessage: (message: ServerMessage) => void) {
    return useFeed<ServerMessage, ClientMessage>(token, onMessage, { url: feedUrl })
}
